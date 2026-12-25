import { cut, tidy } from '../lib/spots.js';
import { app } from '../lib/state.svelte';
import { meant, opened, OWN, pathOf } from './point';
import type { Part } from './shot';

/** What Houston showed from `at` on. It stays in this browser, and only the one that a shared screenshot matches leaves it, with the comment. */
export interface Screen {
  at: number; open: ReturnType<typeof opened>; window: [number, number]; screen: [number, number]; pixels: number;
  /** How far the window is under the top of the screen. Null until a touch told it. */
  top: number | null;
  parts: Part[];
}
/** Houston left the screen. */
interface Gone { at: number; gone: true }

const DAY = 24 * 3600_000, SETTLED = 350, MOST = 2000, STEP = 22;

let db: Promise<IDBDatabase> | null = null;
const base = () => (db ??= new Promise((ok, no) => {
  const r = indexedDB.open('houston.screens', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('screens', { keyPath: 'at' });
  r.onsuccess = () => ok(r.result);
  r.onerror = () => no(r.error);
}));
const store = async (mode: IDBTransactionMode) => (await base()).transaction('screens', mode).objectStore('screens');

let over = false;
async function keep(row: Screen | Gone) {
  if (over) return;
  const s = await store('readwrite');
  s.put(row);
  s.delete(IDBKeyRange.upperBound(row.at - DAY));
}
/** Clears the log and ends it, for a sign-out. */
export async function forget(): Promise<void> {
  over = true;
  const s = await store('readwrite');
  await new Promise<void>((ok) => { s.transaction.oncomplete = s.transaction.onabort = () => ok(); s.clear(); });
}

/** What Houston showed at a time that is known to the second, or null when it was not on the screen. A time that is not `exact` gives the last screen before it. */
export async function screenAt(time: number, exact: boolean): Promise<Screen | null> {
  const s = await store('readonly');
  return new Promise((ok, no) => {
    const r = s.openCursor(IDBKeyRange.upperBound(exact ? time + 999 : time), 'prev');
    r.onerror = () => no(r.error);
    r.onsuccess = () => {
      const row = r.result?.value as Screen | Gone | undefined;
      if (!row) ok(null);
      else if (!('gone' in row)) ok(row);
      else if (exact && row.at <= time) ok(null);
      else r.result!.continue();
    };
  });
}

/** Every part on top somewhere in the window, found on a grid of points. */
function parts(): Part[] {
  const seen = new Set<Element>();
  for (let y = STEP / 2; y < innerHeight; y += STEP) for (let x = STEP / 2; x < innerWidth; x += STEP) {
    const at = document.elementFromPoint(x, y);
    if (at?.closest('#app') && at.id !== 'app' && !at.closest(OWN)) seen.add(meant(at).e);
  }
  return [...seen].map((e) => {
    const r = e.getBoundingClientRect(), words = tidy((e.textContent ?? '').slice(0, 400));
    const label = e.getAttribute('aria-label') ?? (words.length <= 200 ? words : '');
    return { path: pathOf(e).split(' > ').slice(-3).join(' > '), words: cut(label, 40), box: [r.left, r.top, r.width, r.height].map(Math.round) as Part['box'] };
  });
}

/** Keeps the log on a phone: one entry when the screen has settled, or every two seconds while it does not. Gives the function that ends it. */
export function record(): () => void {
  // Safari has no idle time to give, and an iPhone shares no picture to a page.
  if (!('requestIdleCallback' in window)) return () => {};
  let at = 0, since = 0, idle = 0, last = '', top: number | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const write = () => {
    since = idle = 0;
    const row = { open: opened(), window: [innerWidth, innerHeight] as [number, number], screen: [screen.width, screen.height] as [number, number], pixels: devicePixelRatio, top, parts: parts() };
    // A clock or a count that ticks is no new screen.
    const now = JSON.stringify({ ...row, parts: row.parts.map((p) => [p.path, p.words.replace(/\d/g, ''), p.box]) });
    if (now === last) return;
    last = now;
    keep({ at, ...row }).catch((e) => console.error(e));
  };
  const soon = () => { idle = requestIdleCallback(write, { timeout: 1000 }); };
  const stop = () => { clearTimeout(timer); cancelIdleCallback(idle); since = idle = 0; };
  const changed = () => {
    if (app.desk || document.hidden) return;
    at = Date.now();
    since ||= at;
    if (idle) return;
    clearTimeout(timer);
    timer = setTimeout(soon, Math.max(0, Math.min(SETTLED, since + MOST - at)));
  };
  const shown = () => {
    if (!document.hidden) { changed(); return; }
    if (app.desk) return;
    if (since) { stop(); write(); }
    last = '';
    keep({ at: Date.now(), gone: true }).catch((e) => console.error(e));
  };
  const touched = (e: PointerEvent) => { if (e.pointerType === 'touch') top = Math.round(e.screenY - e.clientY); };
  const watch = new MutationObserver(changed);
  watch.observe(document.getElementById('app')!, { subtree: true, childList: true, characterData: true, attributeFilter: ['class', 'style', 'hidden'] });
  addEventListener('scroll', changed, { capture: true, passive: true });
  addEventListener('resize', changed);
  addEventListener('pointerdown', touched, { capture: true, passive: true });
  document.addEventListener('visibilitychange', shown);
  changed();
  return () => {
    stop();
    watch.disconnect();
    removeEventListener('scroll', changed, true);
    removeEventListener('resize', changed);
    removeEventListener('pointerdown', touched, true);
    document.removeEventListener('visibilitychange', shown);
  };
}
