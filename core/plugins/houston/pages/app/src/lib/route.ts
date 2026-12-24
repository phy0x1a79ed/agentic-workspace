import type { Selected } from './types';

export type View = '' | 'status' | 'exhibits';
export type Tab = 'sessions' | 'seats' | 'systems';
export interface Route { selected: Selected | null; seat: string | null; view: View; tab: Tab }

const viewOf = (v: string | undefined): View => (v === 'status' || v === 'exhibits' ? v : '');

/** `#/s/<machine>/<id>` opens a session and `#/seat/<name>` a seat, with `/status` or `/exhibits` behind it. `#/seats` and `#/systems` open those lists. */
export function parseHash(hash: string): Route {
  const [kind, node, id, view] = hash.replace(/^#\/?/, '').split('/').map(decodeURIComponent);
  if (kind === 's' && node && id) return { selected: { node, id }, seat: null, view: viewOf(view), tab: 'sessions' };
  if (kind === 'seat' && node) return { selected: null, seat: node, view: viewOf(id), tab: 'seats' };
  return { selected: null, seat: null, view: '', tab: kind === 'systems' || kind === 'seats' ? kind : 'sessions' };
}

export function hashOf({ selected: s, seat, view, tab }: Route): string {
  const behind = view ? `/${view}` : '';
  if (seat) return `#/seat/${encodeURIComponent(seat)}${behind}`;
  if (s) return `#/s/${encodeURIComponent(s.node)}/${encodeURIComponent(s.id)}${behind}`;
  return tab === 'sessions' ? '#/' : `#/${tab}`;
}
