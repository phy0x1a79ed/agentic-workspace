import type { IconName } from '../lib/icons';
import type { SeatRow } from '../lib/types';

export type Place = 'houston' | 'discord' | 'slack' | 'room';
/** Where a seat is reached: its icon, its colour and its name. The logos are stand-ins. */
export const PLACES: Record<Place, { icon: IconName; color: string; name: string }> = {
  houston: { icon: 'sec', color: '#9cc2ff', name: 'Houston' },
  discord: { icon: 'events', color: '#5865f2', name: 'Discord' },
  slack: { icon: 'hash', color: '#e01e5a', name: 'Slack' },
  room: { icon: 'globe', color: '#2eb67d', name: 'Rooms' },
};

/** A bot chat's id is `<account>/<channel_id>`: Discord's channel ids are all digits, Slack's start with a letter. */
const chatId = (r: SeatRow) => r.id.split('/').slice(1).join('/');
export function placeOf(r: SeatRow): Place {
  if (r.front) return r.front === 'houston' ? 'houston' : 'room';
  return /^\d+$/.test(chatId(r)) ? 'discord' : 'slack';
}

/** The seat's identity: its title, else Secretary for the secretary's seat, the person or the #channel of a bot chat, or the room's name. */
export function labelOf(r: SeatRow, secretary: string): string {
  if (r.title) return r.title;
  if (r.name === secretary) return 'Secretary';
  if (r.front) return r.name;
  const chat = r.name.split('/').slice(1).join('/');
  return placeOf(r) === 'slack' && /^[CG]/.test(chatId(r)) ? `#${chat}` : chat;
}

export type Status = 'Needs you' | 'Error' | 'Active' | 'Standby';
const ORDER: Status[] = ['Needs you', 'Error', 'Active', 'Standby'];

/** `asking` holds the sessions with a question for Tony. Lines that wait with no agent to take them need him too. */
export function statusOf(r: SeatRow, asking: Set<string>, nowS = Date.now() / 1000): Status {
  if ((r.session_id && asking.has(r.session_id)) || (r.queued > 0 && !r.session_id)) return 'Needs you';
  if (r.held || (r.breaker?.hold_until ?? 0) > nowS) return 'Error';
  return r.state === 'occupied' || r.state === 'starting' ? 'Active' : 'Standby';
}

export interface Group { place: Place | 'secretary'; seats: { row: SeatRow; status: Status }[] }

/** The Secretary first, then Discord, Slack and the rooms, each in the order of `ORDER`. A Houston seat stands with the rooms. */
export function groups(rows: SeatRow[], secretary: string, asking: Set<string>): Group[] {
  const rated = rows.map((row) => ({ row, status: statusOf(row, asking) }));
  const of = (p: Place) => rated.filter((s) => s.row.name !== secretary && (placeOf(s.row) === 'houston' ? 'room' : placeOf(s.row)) === p)
    .sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status));
  const out: Group[] = [{ place: 'secretary', seats: rated.filter((s) => s.row.name === secretary) }, ...(['discord', 'slack', 'room'] as const).map((place) => ({ place, seats: of(place) }))];
  return out.filter((g) => g.seats.length);
}
