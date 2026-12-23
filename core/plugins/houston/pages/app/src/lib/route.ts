import type { Selected } from './types';

export type View = '' | 'status' | 'exhibits';
export type Tab = 'sessions' | 'systems';
export interface Route { selected: Selected | null; view: View; tab: Tab }

/** `#/s/<machine>/<id>` opens a session, with `/status` or `/exhibits` behind it. `#/systems` opens Systems. */
export function parseHash(hash: string): Route {
  const [kind, node, id, view] = hash.replace(/^#\/?/, '').split('/').map(decodeURIComponent);
  if (kind === 's' && node && id) return { selected: { node, id }, view: view === 'status' || view === 'exhibits' ? view : '', tab: 'sessions' };
  return { selected: null, view: '', tab: kind === 'systems' ? 'systems' : 'sessions' };
}

export const hashOf = ({ selected: s, view, tab }: Route): string =>
  s ? `#/s/${encodeURIComponent(s.node)}/${encodeURIComponent(s.id)}${view ? `/${view}` : ''}` : tab === 'systems' ? '#/systems' : '#/';
