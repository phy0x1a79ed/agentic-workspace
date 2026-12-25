import type { IconName } from '../lib/icons';
import type { SeatRow } from '../lib/types';

export type Place = 'houston' | 'discord' | 'slack' | 'room';
/** Where a seat is reached: its icon, its colour, the group it stands in and its name, plural and singular. The logos are stand-ins. */
export const PLACES: Record<Place, { icon: IconName; color: string; group: Place; name: string; one: string }> = {
  houston: { icon: 'sec', color: '#9cc2ff', group: 'room', name: 'Houston', one: 'Houston' },
  discord: { icon: 'events', color: '#5865f2', group: 'discord', name: 'Discord', one: 'Discord' },
  slack: { icon: 'hash', color: '#e01e5a', group: 'slack', name: 'Slack', one: 'Slack' },
  room: { icon: 'globe', color: '#2eb67d', group: 'room', name: 'Rooms', one: 'Room' },
};

export function placeOf(r: SeatRow): Place {
  if (r.front === 'houston') return 'houston';
  return r.platform === 'discord' || r.platform === 'slack' ? r.platform : 'room';
}

/** The seat's identity: its title, else Secretary for the secretary's seat, the person or the #channel of a bot chat, or the room's name. */
export function labelOf(r: SeatRow, secretary: string, place = placeOf(r)): string {
  if (r.title) return r.title;
  if (r.name === secretary) return 'Secretary';
  if (r.front) return r.name;
  const chat = r.name.split('/').slice(1).join('/');
  // A Slack channel's id starts with C, a private group's with G.
  return place === 'slack' && /^[CG]/.test(r.id.split('/')[1] ?? '') ? `#${chat}` : chat;
}

export type Status = 'Needs you' | 'Error' | 'Active' | 'Standby';
const ORDER: Status[] = ['Needs you', 'Error', 'Active', 'Standby'];

/** `asking` holds the sessions with a question for Tony. Lines that wait with no agent to take them need him too. */
export function statusOf(r: SeatRow, asking: Set<string>, nowS = Date.now() / 1000): Status {
  if (r.asking || (r.session_id && asking.has(r.session_id)) || (r.queued > 0 && !r.session_id)) return 'Needs you';
  if (r.held || (r.breaker?.hold_until ?? 0) > nowS) return 'Error';
  return r.state === 'occupied' || r.state === 'starting' ? 'Active' : 'Standby';
}

/** Why the seat's agent has not taken a line yet, or nothing once it has them all. */
export function holdOf(r: SeatRow | undefined): string {
  if (!r?.waiting?.length) return '';
  if (r.asking) return `Held by a question in its terminal: ${r.asking}`;
  if ((r.breaker?.hold_until ?? 0) > Date.now() / 1000 || r.held) return 'Held: its agent could not start';
  return r.state === 'occupied' ? 'Waiting to be delivered' : 'Waking up…';
}

export interface Seated { row: SeatRow; status: Status; place: Place }
export interface Group { place: Place | 'secretary'; seats: Seated[] }

/** The Secretary first, then the rooms, Discord and Slack, each in the order of `ORDER`. A Houston seat stands with the rooms. */
export function groups(rows: SeatRow[], secretary: string, asking: Set<string>): Group[] {
  const rated: Seated[] = rows.map((row) => ({ row, status: statusOf(row, asking), place: placeOf(row) }));
  const of = (p: Place) => rated.filter((s) => s.row.name !== secretary && PLACES[s.place].group === p)
    .sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status));
  const out: Group[] = [{ place: 'secretary', seats: rated.filter((s) => s.row.name === secretary) }, ...(['room', 'discord', 'slack'] as const).map((place) => ({ place, seats: of(place) }))];
  return out.filter((g) => g.seats.length);
}
