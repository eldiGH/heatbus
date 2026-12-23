// A room unit as its page says it (docs/notes/admin-page.md, "Rooms and room units as two views"): how it is in a
// word, and the words of what it tells of itself.
import { HEALTH_WORDS, health } from './attention.ts';
import { NONE, deviceName } from './format.ts';
import type { Device, UnitState } from './messages.ts';
import type { Route } from './route.ts';
import { type House, hops, parent } from './tree.ts';

/** A supply's voltage, `23.9 V`. */
export function volts(value: number | null): string {
  return value === null ? NONE : `${value.toFixed(1)} V`;
}

/** Whether the unit's sensors are well, in words. */
export function sensorsWords(state: UnitState | null): string {
  if (state?.sensorsOk === null || state === null) return NONE;
  return state.sensorsOk ? 'All well' : 'Not all well';
}

/** How many errors a device counted since its start, in words; `null` with none, or where that is not known. */
export function countWords(count: number | null): string | null {
  if (count === null || count === 0) return null;
  return `${count} since its start`;
}

/** The coordinator a device hangs on, in words, and its page; `null` for the root, or where the root does not hold it. */
export function whereOf(house: House, path: string): { words: string; to: Route } | null {
  const above = house.devices.get(parent(path) ?? '');
  const port = hops(path)?.at(-1);
  if (!above || port === undefined) return null;
  return {
    words: `Port ${port} of ${deviceName(above, undefined).toLowerCase()}`,
    to: { view: 'device', path: above.path },
  };
}

/** How the unit is, in a word or two; `silent` for one that does not answer (since when, as the view says times). */
export function unitWords(unit: Device, silent: string | null): string {
  return unit.stale && silent !== null ? silent : HEALTH_WORDS[health(unit)];
}
