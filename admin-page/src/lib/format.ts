// How the page writes the house's figures: one decimal for temperatures, as the
// room unit's glass shows them, whole numbers for the rest; a dash for none.

import type { Device, Zone } from './messages.ts';

/** No value. */
export const NONE = '–';

/** A temperature, `21.5°`. */
export function degrees(value: number | null): string {
  return value === null ? NONE : `${value.toFixed(1)}°`;
}

/** A whole number with its unit, `45 %`, `650 ppm`. */
export function whole(value: number | null, unit: string): string {
  return value === null ? NONE : `${Math.round(value).toLocaleString('en')} ${unit}`;
}

/** What a zone's setpoint comes from (`SetpointSource`'s names), in words. */
export function sourceWords(source: string | null): string | null {
  switch (source) {
    case 'schedule':
      return 'by its schedule';
    case 'manual':
      return 'set by hand';
    case 'hold':
      return 'held';
    case 'no_clock':
      return 'set by hand: the clock is not set';
    case null:
      return null;
    default:
      return source.replaceAll('_', ' ');
  }
}

/** What is wrong with a zone's regulation, in words, if anything; the worst first. */
export function zoneTrouble(zone: Zone): string | null {
  if (zone.unit === null) return 'No room unit yet';
  if (zone.stale) return 'Its room unit does not answer';
  switch (zone.regulation) {
    case 'lost':
      return 'No reading for 30 min: a safe share of the time open';
    case 'holding':
      return 'No reading for 5 min: regulating on the last one';
    case 'boot':
      return 'Starting: open until the first readings';
    case 'ok':
    case null:
      break;
  }
  if (zone.condensationCapped) return 'Very humid: the condensation guard is at its limit';
  if (zone.clamped) return 'Its setpoint lies outside its limits';
  return null;
}

/** A device's name in the tree: its zone's, where it is a zone's unit. */
export function deviceName(device: Device, zone: Zone | undefined): string {
  if (device.path === 'root') return 'Root coordinator';
  if (device.kind === 'coordinator') return 'Coordinator';
  return zone?.name ?? 'Room unit';
}

/** A device's path as the tools write it: `root`, `port 2 › 1`. */
export function pathWords(path: string): string {
  return path === 'root' ? 'root' : `port ${path.replaceAll('-', ' › ')}`;
}
