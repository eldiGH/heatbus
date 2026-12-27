// Away (§8.7, `heatbus_node::away`): one temperature held in every room with a room unit until a time, set and ended
// at once from the rooms' overview (`views/Away.svelte`). The root keeps it and tells the rooms; here is what the
// page says of it. (`lib/away.ts` is another thing: this page, while nobody looks at it.)

import type { Command } from './control.ts';
import { degrees, onDuty, zoneName } from './format.ts';
import { type Until, reheats } from './hold.ts';
import type { Away, Zone } from './messages.ts';
import { clockDay } from './time.ts';
import type { House } from './tree.ts';
import { zonesInOrder } from './tree.ts';

/** The lowest and the highest temperature it takes, °C: a setpoint's absolute range. */
export const AWAY_MIN = 5;
export const AWAY_MAX = 30;

/** The names of `zones` in a sentence: "Kitchen", "Kitchen and Bath", "Kitchen, Bath and Hall". */
export function listed(zones: readonly Zone[]): string {
  const names = zones.map(zoneName);
  const last = names.pop() ?? '';
  return names.length === 0 ? last : `${names.join(', ')} and ${last}`;
}

/** The sentence `one` or `many` for `zones`, after their names; none for no zone. */
function said(zones: readonly Zone[], one: string, many: string): string[] {
  return zones.length === 0 ? [] : [`${listed(zones)} ${zones.length === 1 ? one : many}`];
}

/** Rooms with a temperature each: "Bath 18.0°, Kitchen 16.5°". */
function each(rooms: readonly (readonly [Zone, number])[]): string {
  return rooms.map(([zone, value]) => `${zoneName(zone)} ${degrees(value)}`).join(', ');
}

/** What `zone` takes of `value`, by its own limits. */
function within(zone: Zone, value: number): number {
  return Math.min(zone.max, Math.max(zone.min, value));
}

/** The rooms whose limits keep them from `value`, each with what it takes instead. */
function limited(zones: readonly Zone[], value: number): string[] {
  const others = zones.map((zone) => [zone, within(zone, value)] as const).filter(([, own]) => own !== value);
  return others.length === 0 ? [] : [`By their own limits: ${each(others)}.`];
}

/** The rooms that follow Away at `value` at another temperature: by their limits, or changed there since. */
function differing(zones: readonly Zone[], value: number): string[] {
  const others = zones.flatMap((zone) =>
    zone.setpoint === null || zone.setpoint === value ? [] : [[zone, zone.setpoint] as const],
  );
  return others.length === 0 ? [] : [`At a temperature of their own: ${each(others)}.`];
}

/**
 * What is said before Away at `value` until `end` is set: of the rooms it does not mean, or not at that temperature,
 * and that floors cooled for longer than a day take hours to warm again (by the rooms' normal temperatures: their
 * weeks are not read here).
 */
export function awayPlan(house: Pick<House, 'zones'>, value: number, end: Until | null): string[] {
  const zones = zonesInOrder(house.zones);
  const cold = zones.some((zone) => zone.unit !== null && reheats(end, within(zone, value), zone.normal));
  return [
    ...(cold
      ? ['Floors take hours to warm a house again: to come back to warm rooms, choose an end about half a day earlier.']
      : []),
    ...limited(
      zones.filter((zone) => zone.unit !== null),
      value,
    ),
    ...said(
      zones.filter(onDuty),
      'has no room unit and keeps its duty cycle.',
      'have no room unit and keep their duty cycles.',
    ),
  ];
}

/** What is said of Away as it stands. */
export interface AwayWords {
  /** What runs, at `now`; `null` where nothing does. */
  title: string | null;
  /** What to know of single rooms. */
  rooms: readonly string[];
}

/** `away` in words at `now`, the rooms as `house` has them. */
export function awayWords(away: Away, house: Pick<House, 'zones'>, now: number): AwayWords {
  const zones = zonesInOrder(house.zones);
  const waiting = zones.filter((zone) => away.waiting.includes(zone.zone));
  const silent = waiting.filter((zone) => zone.stale);
  if (away.until === null) {
    return {
      title: null,
      rooms: said(
        silent,
        'hears that Away has ended once its unit answers.',
        'hear that Away has ended once their units answer.',
      ),
    };
  }
  const following = zones.filter((zone) => away.rooms.includes(zone.zone) || away.waiting.includes(zone.zone));
  const own = zones.filter((zone) => zone.unit !== null && !following.includes(zone));
  return {
    title: `Away at ${degrees(away.value)} until ${clockDay(away.until, now)}`,
    rooms: [
      ...said(silent, 'gets it once its unit answers.', 'get it once their units answer.'),
      ...differing(
        following.filter((zone) => !waiting.includes(zone)),
        away.value,
      ),
      ...said(own, 'left it, and goes its own way.', 'left it, and go their own way.'),
      ...said(zones.filter(onDuty), 'keeps its duty cycle.', 'keep their duty cycles.'),
    ],
  };
}

/** Whether what `zone` heats to is Away's: it follows the one that runs. */
export function isAway(away: Away | null, zone: Zone): boolean {
  return away !== null && away.until !== null && zone.hold !== null && away.rooms.includes(zone.zone);
}

/** The command that sets Away at `value` until the time chosen; `null` where none is. */
export function awayCommand(value: number, end: Until | null): Command | null {
  return end?.kind === 'ok' ? { type: 'away', value, minutes: end.minutes } : null;
}
