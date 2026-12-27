// How long a hold is asked for: one of a few lengths, or until an hour of the clock, today or on a day of the
// calendar (docs/notes/admin-page.md, "A room's control, second pass"). The root takes whole minutes; a hold may last
// days, as its coordinator keeps it for the room unit.

import { degrees } from './format.ts';
import { clockDay } from './time.ts';

/** The lengths a hold is offered for, in minutes. */
export const HOLDS = [60, 120, 240, 480] as const;
/** The longest hold the root takes, in minutes (`MAX_HOLD_MIN` in `heatbus_node::mqtt::command`): 136 years. */
export const MOST_MIN = 71_582_788;

/** A hold until an hour of the clock. */
export type Until =
  /** `minutes` from now, ending at `at`. */
  | { kind: 'ok'; minutes: number; at: number }
  /** That hour of that day has passed. */
  | { kind: 'past' }
  /** That day is further off than the root counts. */
  | { kind: 'far' };

/**
 * The hold from `now` until `hour`, as a time field gives it ("07:30"), on `day`, as a date field gives it
 * ("2026-12-30"), by this browser's clock; with no day, the next time the clock shows that hour. `null` where `hour`
 * is no hour or `day` no day.
 */
export function until(hour: string, day: string, now: number): Until | null {
  const time = /^(\d{1,2}):(\d{2})$/.exec(hour);
  const date = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!time || (day !== '' && !date)) return null;
  const [hours, minutes] = [Number(time[1]), Number(time[2])];
  if (hours > 23 || minutes > 59) return null;
  const end = new Date(now);
  if (date) {
    const [year, month, dayOfMonth] = [Number(date[1]), Number(date[2]) - 1, Number(date[3])];
    end.setFullYear(year, month, dayOfMonth);
    // A day the calendar has not: the 31st of a month of 30 would come out as the 1st of the next.
    if (end.getMonth() !== month || end.getDate() !== dayOfMonth) return null;
  }
  end.setHours(hours, minutes, 0, 0);
  if (end.getTime() <= now) {
    if (date) return { kind: 'past' };
    // The minute that runs now is tomorrow's: a hold of no length is none.
    end.setDate(end.getDate() + 1);
  }
  // The root takes whole minutes, so they are rounded up: the hold ends within the minute that begins at its hour,
  // and reads as that hour, not the minute before.
  const length = Math.ceil((end.getTime() - now) / 60_000);
  return length > MOST_MIN ? { kind: 'far' } : { kind: 'ok', minutes: length, at: end.getTime() };
}

/** The fields of a hold's end `at`, as `until` reads them. */
export function fieldsOf(at: number): { hour: string; day: string } {
  const end = new Date(at);
  const two = (n: number) => String(n).padStart(2, '0');
  return {
    hour: `${two(end.getHours())}:${two(end.getMinutes())}`,
    day: `${end.getFullYear()}-${two(end.getMonth() + 1)}-${two(end.getDate())}`,
  };
}

/** A length of `minutes` in words: "45 min", "2 h", "9 h 20 min", "3 days", "2 days 17 h 5 min"; days from two on. */
export function lengthWords(minutes: number): string {
  const days = minutes >= 2 * 1440 ? Math.floor(minutes / 1440) : 0;
  const hours = Math.floor((minutes - days * 1440) / 60);
  const parts = [
    [days, 'days'],
    [hours, 'h'],
    [minutes % 60, 'min'],
  ] as const;
  const said = parts.filter(([count]) => count > 0).map(([count, unit]) => `${count} ${unit}`);
  return said.length > 0 ? said.join(' ') : '0 min';
}

/** What is said at `now` of a hold until an hour, before it is asked for. */
export function untilWords(hold: Until | null, now: number): string {
  if (hold === null) return 'Choose the hour it is held until, and the day where that is not the next time it comes.';
  if (hold.kind === 'past') return 'That hour has passed.';
  if (hold.kind === 'far') return 'That is further off than a hold can last.';
  return `Until ${clockDay(hold.at, now)}, ${lengthWords(hold.minutes)} from now.`;
}

/** How long a change must last for a floor to cool through, in minutes: a longer one is worth a word on its end. */
const COOLED_MIN = 1440;

/**
 * Whether a change that ends at `end` leaves a floor cooled through, where it was at `value` and `then` follows, °C.
 */
export function reheats(end: Until | null, value: number, then: number): boolean {
  return end?.kind === 'ok' && end.minutes > COOLED_MIN && value < then;
}

/**
 * What is said before a room is held at `value` until `end` where `then` follows it, °C: that the floor takes hours
 * to warm it again (§8.7, a hint alone: nothing begins to heat before the end). `null` where that is no matter.
 */
export function reheatWords(end: Until | null, value: number, then: number): string | null {
  if (!reheats(end, value, then)) return null;
  return `The floor takes hours to warm the room back to ${degrees(then)}: to find it warm by then, choose an end about half a day earlier.`;
}
