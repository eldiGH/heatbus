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
}

/** `zone`'s settings. */
export function roomForm({ name, min, max, guard, guardMargin, guardMax }: Zone): RoomForm {
  return { name: name ?? '', min, max, guard, guardMargin, guardMax };
}

/** The room's form as the root holds it once it took it. */
export function roomTaken(form: RoomForm): RoomForm {
  return { ...form, name: form.name.trim() };
}

/** Why the root would not take `name` for `zone`; `null` where it would. A zone is in use while it has a unit or a
 * name: one with neither would be gone from the page, and nothing here would bring it back. */
export function roomNameError(name: string, zone: Zone): string | null {
  if (name.trim() === '') return zone.unit === null ? 'A room without a unit needs a name.' : null;
  return nameFault(name);
}

/** A `zone_settings` message: the fields changed, under the root's names. */
export interface ZoneSettings {
  type: 'zone_settings';
  zone: number;
  /** Its name's bytes in base64 (`lib/name.ts`). */
  name?: string;
  min?: number;
  max?: number;
  guard?: boolean;
  guard_margin?: number;
  guard_max?: number;
}

/** The message that sets the fields of `change` for the zone numbered `zone`. */
export function zoneSettings(zone: number, change: Partial<RoomForm>): ZoneSettings {
  const { name, guardMargin, guardMax, ...same } = change;
  return {
    type: 'zone_settings',
    zone,
    ...same,
    ...(name === undefined ? {} : { name: btoa(String.fromCharCode(...nameBytes(name))) }),
    ...(guardMargin === undefined ? {} : { guard_margin: guardMargin }),
    ...(guardMax === undefined ? {} : { guard_max: guardMax }),
  };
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
