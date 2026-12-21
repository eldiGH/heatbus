// The house's time zone as its form in Settings shows it (§8.1): the usual ones by name, and any other by its offset
// and its summer time's days, each a weekday of a month (`heatbus_control::time`).

import type { TimeZone } from './messages.ts';

/** Summer time's days and hours, as the registers hold them; none while `dst_save` is 0. */
type Summer = Omit<TimeZone, 'tz_offset'>;

/** The European Union's, at 01:00 UTC everywhere: at `offset` minutes from UTC. */
const europe = (offset: number): Summer => ({
  dst_save: 60,
  dst_start: 350,
  dst_start_time: 60 + offset,
  dst_end: 1050,
  dst_end_time: 120 + offset,
});
const NORTH_AMERICA: Summer = { dst_save: 60, dst_start: 320, dst_start_time: 120, dst_end: 1110, dst_end_time: 120 };
const AUSTRALIA: Summer = { dst_save: 60, dst_start: 1010, dst_start_time: 120, dst_end: 410, dst_end_time: 180 };
const NEW_ZEALAND: Summer = { ...AUSTRALIA, dst_start: 950 };

/** The time zones offered by name: their offset, minutes, and their summer time. */
const NAMED: readonly (readonly [name: string, offset: number, summer: Summer | null])[] = [
  ['Pacific Time (Los Angeles, Vancouver)', -480, NORTH_AMERICA],
  ['Arizona', -420, null],
  ['Mountain Time (Denver, Calgary)', -420, NORTH_AMERICA],
  ['Central Time (Chicago, Winnipeg)', -360, NORTH_AMERICA],
  ['Eastern Time (New York, Toronto)', -300, NORTH_AMERICA],
  ['Atlantic Time (Halifax)', -240, NORTH_AMERICA],
  ['Brazil (São Paulo), Argentina', -180, null],
  ['Iceland', 0, null],
  ['Western Europe (London, Lisbon)', 0, europe(0)],
  ['Central Europe (Warsaw, Berlin, Paris)', 60, europe(60)],
  ['Eastern Europe (Helsinki, Athens, Kyiv)', 120, europe(120)],
  ['Turkey (Istanbul)', 180, null],
  ['India', 330, null],
  ['China, Singapore, Western Australia', 480, null],
  ['Japan, Korea', 540, null],
  ['Queensland (Brisbane)', 600, null],
  ['Eastern Australia (Sydney, Melbourne)', 600, AUSTRALIA],
  ['New Zealand (Auckland)', 720, NEW_ZEALAND],
];

/** The named time zones' names. */
export const NAMES: readonly string[] = NAMED.map(([name]) => name);

/** What to set for the time zone named `name`; nothing for one it does not know. One without summer time leaves its days as they are. */
export function named(name: string): Partial<TimeZone> {
  const zone = NAMED.find(([n]) => n === name);
  return zone ? { tz_offset: zone[1], ...(zone[2] ?? { dst_save: 0 }) } : {};
}

/** The name of `zone`; `null` where it is none of those named. */
export function nameOf(zone: TimeZone): string | null {
  const same = (name: string) => {
    const wanted = { ...zone, ...named(name) };
    return (Object.keys(zone) as (keyof TimeZone)[]).every((key) => wanted[key] === zone[key]);
  };
  return NAMES.find(same) ?? null;
}

/** A length of `minutes` as `hh:mm`: a time of day, as `<input type="time">` takes it. */
export function clockText(minutes: number): string {
  const two = (n: number) => String(n).padStart(2, '0');
  return `${two(Math.floor(minutes / 60))}:${two(minutes % 60)}`;
}

/** The minutes after midnight of `text`, `hh:mm`; `null` for anything else, as a time not typed whole. */
export function clockMinutes(text: string): number | null {
  const [, h, min] = /^(\d\d):(\d\d)$/.exec(text) ?? [];
  if (h === undefined || min === undefined) return null;
  const minutes = Number(h) * 60 + Number(min);
  return Number(h) < 24 && Number(min) < 60 ? minutes : null;
}

/** An offset of `minutes` from UTC: "UTC+01:00". */
export function offsetText(minutes: number): string {
  return `UTC${minutes < 0 ? '−' : '+'}${clockText(Math.abs(minutes))}`;
}

/** The offsets to choose from, minutes: every half hour the register takes, the quarters in use, and `current`. */
export function offsets(current: number): number[] {
  const halves = Array.from({ length: (840 + 720) / 30 + 1 }, (_, i) => i * 30 - 720);
  return [...new Set([...halves, 345, 525, 765, current])].sort((a, b) => a - b);
}

/** What summer time may add, minutes, and `current`. */
export function savings(current: number): number[] {
  return [...new Set([30, 60, 120, ...(current > 0 ? [current] : [])])].sort((a, b) => a - b);
}

/** A day of a year: which of a month's weekdays. */
export interface Day {
  /** 1 to 12. */
  month: number;
  /** 1 to 4, 5 for the last. */
  week: number;
  /** 0 to 6, 0 for Sunday. */
  weekday: number;
}

/** The day a register holds. */
export function dayOf(value: number): Day {
  return { month: Math.floor(value / 100), week: Math.floor(value / 10) % 10, weekday: value % 10 };
}

/** The register's value for `day`. */
export function dayValue({ month, week, weekday }: Day): number {
  return month * 100 + week * 10 + weekday;
}
