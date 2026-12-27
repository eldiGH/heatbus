// What the forms of settings hold (`lib/draft.ts`): a room's own, on its page, and what every room unit's glass
// shows, in Settings; and the words of their choices.

import { nameBytes, nameFault } from './name.ts';
import type { Glass, Zone } from './messages.ts';

/** A room's settings, as its form holds them. */
export interface RoomForm {
  /** Its name; empty for none. */
  name: string;
  /** Its limits, °C. */
  min: number;
  max: number;
  /** Whether its condensation guard runs (§10.5), how far above the dew point it keeps the room, K, and the most it heats to for that, °C. */
  guard: boolean;
  guardMargin: number;
  guardMax: number;
  /** After how long a change at its wall goes back at the latest, s, 0 where it stays; and the ends of what the wall
   * can set, °C, `null` for the room's own limit (`wallRange`). */
  wallHold: number;
  wallMin: number | null;
  wallMax: number | null;
}

/** `zone`'s settings. */
export function roomForm({ name, min, max, guard, guardMargin, guardMax, wallHold, wallMin, wallMax }: Zone): RoomForm {
  return { name: name ?? '', min, max, guard, guardMargin, guardMax, wallHold, wallMin, wallMax };
}

/** The room's form as the root holds it once it took it. */
export function roomTaken(form: RoomForm): RoomForm {
  return { ...form, name: form.name.trim() };
}

/** What the wall can set, °C, lowest and highest: what `form` says, inside the room's limits, and those where it says
 * nothing, as the room unit has it (`Policy::wall`). */
export function wallRange(form: Pick<RoomForm, 'min' | 'max' | 'wallMin' | 'wallMax'>): [low: number, high: number] {
  const inside = (value: number) => Math.min(Math.max(value, form.min), form.max);
  return [inside(form.wallMin ?? form.min), inside(form.wallMax ?? form.max)];
}

/** The change that makes `to` the end `end` of what the wall can set in `form`: as far as the room's own limit, no
 * range of the wall's own, so it follows that limit when it moves. */
export function wallEnd(form: RoomForm, end: 'wallMin' | 'wallMax', to: number): Partial<RoomForm> {
  return { [end]: to === (end === 'wallMin' ? form.min : form.max) ? null : to };
}

/** Why the root would not take `name` for `zone`; `null` where it would. A zone is in use while it has a unit or a
 * name: one with neither would be gone from the page, and nothing here would bring it back. */
export function roomNameError(name: string, zone: Zone): string | null {
  if (name.trim() === '') return zone.unit === null ? 'A room without a unit needs a name.' : null;
  return nameFault(name);
}

/** What takes a setting back to the root's default. */
export type Default = 'default';

/** A `zone_settings` message: the fields changed, under the root's names. */
export interface ZoneSettings {
  type: 'zone_settings';
  zone: number;
  /** Its name's bytes in base64 (`lib/name.ts`). */
  name?: string;
  min?: number | Default;
  max?: number | Default;
  guard?: boolean | Default;
  guard_margin?: number | Default;
  guard_max?: number | Default;
  wall_hold?: number | Default;
  wall_min?: number | Default;
  wall_max?: number | Default;
  /** Its normal temperature, which a room's everyday control sets (`lib/control.ts`): here only taken back. */
  normal?: Default;
  /** What opens and closes its loops without a unit, and the share of the time they are open then, % (`lib/place.ts`). */
  control?: Zone['control'] | Default;
  share?: number | Default;
  /** Its unit's path (`lib/place.ts`); its loops' coordinator and channels (`lib/manifold.ts`). */
  unit?: string | null;
  board?: string;
  channels?: number;
  channels_nc?: number;
  channels_no?: number;
  /** How long the loop on each of `channels` is, m, the lowest channel's first, 0 for unknown, a space between. */
  lengths?: string;
}

/** The message that sets the fields of `change` for the zone numbered `zone`. */
export function zoneSettings(zone: number, change: Partial<RoomForm>): ZoneSettings {
  const { name, guardMargin, guardMax, wallHold, wallMin, wallMax, ...same } = change;
  return {
    type: 'zone_settings',
    zone,
    ...same,
    ...(name === undefined ? {} : { name: btoa(String.fromCharCode(...nameBytes(name))) }),
    ...(guardMargin === undefined ? {} : { guard_margin: guardMargin }),
    ...(guardMax === undefined ? {} : { guard_max: guardMax }),
    ...(wallHold === undefined ? {} : { wall_hold: wallHold }),
    ...(wallMin === undefined ? {} : { wall_min: wallMin ?? 'default' }),
    ...(wallMax === undefined ? {} : { wall_max: wallMax ?? 'default' }),
  };
}

/** The lengths offered after which a change at the wall goes back, h. */
const WALL_HOURS = [0.5, 1, 2, 3, 4, 6, 8, 12];

/** `s` seconds as a length: "2 h", "1 h 30 min", "45 s". */
function length(s: number): string {
  const parts = [
    [Math.floor(s / 3600), 'h'],
    [Math.floor(s / 60) % 60, 'min'],
    [s % 60, 's'],
  ] as const;
  return parts.flatMap(([n, unit]) => (n > 0 ? [`${n} ${unit}`] : [])).join(' ');
}

/** The choices of what a change at the wall does: after how many seconds it goes back, 0 where it stays; `current` among
 * them, whatever it is. */
export function wallChoices(current: number): (readonly [seconds: number, words: string])[] {
  const lengths = new Set([...WALL_HOURS.map((h) => h * 3600), current]);
  lengths.delete(0);
  const sorted = [...lengths].sort((a, b) => a - b);
  return [[0, 'Stays'], ...sorted.map((s) => [s, `Goes back after ${length(s)}`] as const)];
}

/** A setting's choices: each value's name in the register map, and its words. */
export type Choices = readonly (readonly [value: string, words: string])[];

/** The choices of what the glass shows, by setting; `date_format`'s show a day as `language` writes it. */
export function glassChoices(language: string): Record<keyof Glass, Choices> {
  const [day, dayMonth, monthDay] = language === 'polish' ? ['CZ', '10 GRU', 'GRU 10'] : ['THU', '10 DEC', 'DEC 10'];
  return {
    language: [
      ['polish', 'Polski'],
      ['english', 'English'],
    ],
    clock_show: [
      ['date_and_time', 'Date and time'],
      ['time', 'Time only'],
      ['hidden', 'Neither'],
    ],
    time_format: [
      ['by_language', 'By language'],
      ['h24', '21:47'],
      ['h12', '9:47 PM'],
    ],
    date_format: [
      ['by_language', 'By language'],
      ['weekday_day_month_name', `${day} ${dayMonth}`],
      ['weekday_month_name_day', `${day} ${monthDay}`],
      ['weekday_day_month', `${day} 10.12`],
      ['day_month', '10.12'],
      ['day_month_year', '10.12.2026'],
      ['iso', '2026-12-10'],
    ],
    accent: [
      ['amber', 'Amber'],
      ['blue', 'Blue'],
      ['green', 'Green'],
      ['rose', 'Rose'],
      ['violet', 'Violet'],
    ],
  };
}
