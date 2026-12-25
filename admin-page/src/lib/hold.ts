// How long a hold is asked for: one of a few lengths, or until an hour of the clock (docs/notes/admin-page.md, "A room's
// control, second pass"). The root takes whole minutes, and the room unit counts a hold in a 16-bit number of seconds,
// so the longest is 18 h 12 min.

import { clock } from './time.ts';

/** The lengths a hold is offered for, in minutes. */
export const HOLDS = [60, 120, 240, 480] as const;
/** The longest hold, in minutes (`MAX_HOLD_MIN` in `heatbus_node::mqtt::command`). */
export const MOST_MIN = 1092;

/** A hold until an hour of the clock. */
export type Until =
  /** `minutes` from now, ending at `at`, which is `tomorrow` or still today. */
  | { kind: 'ok'; minutes: number; at: number; tomorrow: boolean }
  /** That hour comes later than the longest hold reaches. */
  | { kind: 'far' };

/**
 * The hold from `now` until `text`, an hour as a time field gives it ("07:30"), next comes by this browser's clock;
 * `null` where `text` is no hour.
 */
export function until(text: string, now: number): Until | null {
  const match = /^(\d{1,2}):(\d{2})$/.exec(text);
  if (!match) return null;
  const [hour, minute] = [Number(match[1]), Number(match[2])];
  if (hour > 23 || minute > 59) return null;
  const today = new Date(now);
  const end = new Date(now);
  end.setHours(hour, minute, 0, 0);
  // The minute that runs now is tomorrow's: a hold of no length is none. The root takes whole minutes, so they are
  // rounded up: the hold ends within the minute that begins at its hour, and reads as that hour, not the minute before.
  if (end.getTime() <= now) end.setDate(end.getDate() + 1);
  const minutes = Math.ceil((end.getTime() - now) / 60_000);
  if (minutes > MOST_MIN) return { kind: 'far' };
  return { kind: 'ok', minutes, at: end.getTime(), tomorrow: end.getDate() !== today.getDate() };
}

/** A length of `minutes` in words: "45 min", "2 h", "9 h 20 min". */
export function lengthWords(minutes: number): string {
  if (minutes < 60) return `${minutes} min`;
  return minutes % 60 === 0 ? `${minutes / 60} h` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

/** What is said of a hold until an hour, before it is asked for. */
export function untilWords(hold: Until | null): string {
  if (hold === null) return 'Choose the hour it is held until.';
  if (hold.kind === 'far') return `That is more than ${lengthWords(MOST_MIN)} away, the longest a hold lasts.`;
  return `Until ${clock(hold.at)}${hold.tomorrow ? ' tomorrow' : ''}, ${lengthWords(hold.minutes)} from now.`;
}
