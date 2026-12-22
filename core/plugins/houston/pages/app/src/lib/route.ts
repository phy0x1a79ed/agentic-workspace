import type { Selected } from './types';

export type Home = 'tree' | 'events' | 'machines';
export type Tab = 'chat' | 'events' | 'status' | 'files';
export const tabs: { id: Tab; label: string }[] = [
  { id: 'chat', label: 'Chat' }, { id: 'events', label: 'Events' }, { id: 'status', label: 'Status' }, { id: 'files', label: 'Files' },
];

export interface Route { selected: Selected | null; tab: Tab; home: Home }

/** `#/s/<machine>/<id>/<tab>` opens a session, `#/events` and `#/machines` a home view. */
export function parseHash(hash: string): Route {
  const [kind, node, id, tab] = hash.replace(/^#\/?/, '').split('/').map(decodeURIComponent);
  if (kind === 's' && node && id) {
    return { selected: { node, id }, tab: tabs.some((t) => t.id === tab) ? (tab as Tab) : 'chat', home: 'tree' };
  }
  return { selected: null, tab: 'chat', home: kind === 'events' || kind === 'machines' ? kind : 'tree' };
}

export function sessionHash(s: Selected, tab: Tab): string {
  return `#/s/${encodeURIComponent(s.node)}/${encodeURIComponent(s.id)}/${tab}`;
}

export const homeHash = (home: Home): string => `#/${home}`;
