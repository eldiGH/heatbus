// A room unit as its page says it (docs/notes/admin-page.md, "Rooms and room units as two views"): how it is in a
// word, the words of what it tells of itself, its sensors, and their calibration offsets as the page edits them.
import { HEALTH_WORDS, health } from './attention.ts';
import type { BoardSettings } from './board.ts';
import { NONE, deviceName } from './format.ts';
import type { Device, Offsets, UnitState } from './messages.ts';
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
    words: `Port ${port} of ${above.name ?? deviceName(above, undefined).toLowerCase()}`,
    to: { view: 'device', path: above.path },
  };
}

/** How the unit is, in a word or two; `silent` for one that does not answer (since when, as the view says times). */
export function unitWords(unit: Device, silent: string | null): string {
  return unit.stale && silent !== null ? silent : HEALTH_WORDS[health(unit)];
}

/** One of a unit's calibration offsets. */
export type OffsetKey = keyof Offsets;

/** How one offset is shown and typed. */
interface OffsetField {
  /** What it corrects, in a word. */
  label: string;
  /** The unit it is shown in. */
  unit: string;
  /** How many of the feed's units make one shown: pressure is told in Pa and shown in hPa. */
  scale: number;
  /** The step of its field, and the furthest from 0 its register takes, both as shown. */
  step: number;
  limit: number;
  /** How many decimals it is shown with. */
  digits: number;
}

/** The offsets, in the order of their sensors. */
export const OFFSETS: Readonly<Record<OffsetKey, OffsetField>> = {
  cal_temp: { label: 'Temperature', unit: '°C', scale: 1, step: 0.1, limit: 5, digits: 2 },
  cal_rh: { label: 'Humidity', unit: '%', scale: 1, step: 0.5, limit: 20, digits: 1 },
  cal_co2: { label: 'CO₂', unit: 'ppm', scale: 1, step: 10, limit: 1000, digits: 0 },
  cal_pressure: { label: 'Pressure', unit: 'hPa', scale: 100, step: 0.1, limit: 50, digits: 1 },
};

/** The sensors a unit may have, by their bit in `fitted` and `healthy` (`SensorFlags`), with what each measures and
 * the offsets added to that. */
const SENSORS: readonly { name: string; chip: string; offsets: readonly OffsetKey[] }[] = [
  { name: 'Temperature and humidity', chip: 'SHT4x', offsets: ['cal_temp', 'cal_rh'] },
  { name: 'CO₂', chip: 'SCD4x', offsets: ['cal_co2'] },
  { name: 'VOC and NOx', chip: 'SGP4x', offsets: [] },
  { name: 'Pressure', chip: 'BMP390', offsets: ['cal_pressure'] },
  { name: 'Light', chip: 'APDS-9960', offsets: [] },
];

/** One sensor of a unit, as its page lists it. */
export interface SensorRow {
  name: string;
  chip: string;
  /** Whether it works, has failed, answers without being believed, or is not on this unit, which is no fault: a unit
   * may be built without it. */
  state: 'well' | 'failed' | 'doubted' | 'absent';
  words: string;
  /** The offsets added to what it reads. */
  offsets: readonly OffsetKey[];
}

const SENSOR_WORDS: Readonly<Record<SensorRow['state'], string>> = {
  well: 'Works',
  failed: 'Does not answer',
  doubted: 'Reads wrong: not used',
  absent: 'Not fitted',
};

/** A unit's sensors, each with how it is, by what the unit tells of them and its `errors`: `sensor_wrong` is of its
 * thermometer, the first. `null` where the root does not tell which it has. */
export function sensorRows(state: UnitState | null, errors: readonly string[]): SensorRow[] | null {
  if (state?.fitted === null || state?.healthy === null || state === null) return null;
  const { fitted, healthy } = state;
  const has = (mask: number, bit: number) => ((mask >>> bit) & 1) === 1;
  const stateOf = (bit: number): SensorRow['state'] => {
    if (!has(fitted, bit)) return 'absent';
    if (!has(healthy, bit)) return 'failed';
    return bit === 0 && errors.includes('sensor_wrong') ? 'doubted' : 'well';
  };
  return SENSORS.map(({ name, chip, offsets }, bit) => {
    const sensor = stateOf(bit);
    return { name, chip, state: sensor, words: SENSOR_WORDS[sensor], offsets };
  });
}

/** Whether any of `rows` has an offset to set: a sensor not fitted has none. */
export function calibrates(rows: readonly SensorRow[]): boolean {
  return rows.some(({ state, offsets }) => state !== 'absent' && offsets.length > 0);
}

/** An offset as its field shows it: `-0.35`, `1.5`, `0`. */
export function offsetShown(key: OffsetKey, value: number): string {
  const { scale, digits } = OFFSETS[key];
  return String(Number((value / scale).toFixed(digits)));
}

/** An offset in words: `+0.35 °C`, `−1.5 %`, `None` for 0. */
export function offsetWords(key: OffsetKey, value: number): string {
  if (value === 0) return 'None';
  const shown = offsetShown(key, Math.abs(value));
  return `${value < 0 ? '−' : '+'}${shown} ${OFFSETS[key].unit}`;
}

/** The offset that `text`, typed into its field, stands for, in the feed's unit; `null` where it is no number, or
 * further from 0 than the unit takes. Nothing typed is none. */
export function offsetOf(key: OffsetKey, text: string): number | null {
  const { scale, limit, digits } = OFFSETS[key];
  const typed = text.trim().replace(',', '.').replace('−', '-');
  const value = typed === '' ? 0 : Number(typed);
  if (!Number.isFinite(value) || Math.abs(value) > limit) return null;
  // To what the unit keeps: 0.01 K and %, 1 ppm, 1 Pa.
  const kept = Number((value * scale).toFixed(scale === 1 ? Math.min(digits, 2) : 0));
  // Not -0, which would differ from what the root tells.
  return kept === 0 ? 0 : kept;
}

/** The message that sets the offsets of `change` on the room unit at `path`. */
export function unitSettings(path: string, change: Partial<Offsets>): BoardSettings {
  return { type: 'board_settings', path, ...change };
}
