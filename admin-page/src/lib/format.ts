// How the page writes the house's figures: one decimal for temperatures, as the
// room unit's glass shows them, whole numbers for the rest; a dash for none.

import { CYCLE_MIN, leftWords, openMinutesOf } from './cycle.ts';
import type { Device, Zone } from './messages.ts';
import { clock } from './time.ts';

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

/** A pressure in Pa, as `983 hPa`. */
export function hectopascals(pascals: number | null): string {
  return whole(pascals === null ? null : pascals / 100, 'hPa');
}

/** What a zone's setpoint comes from (`SetpointSource`'s names), in words. */
export function sourceWords(source: string | null): string | null {
  switch (source) {
    case 'schedule':
      return 'by its schedule';
    case 'normal':
      return 'as normal';
    case 'hold':
      return 'held';
    case 'no_clock':
      return 'as normal: the clock is not set';
    case null:
      return null;
    default:
      return source.replaceAll('_', ' ');
  }
}

/**
 * Whether a zone heats now: its loop is open. A zone whose unit is silent heats too, on the failsafe's duty (§10.4),
 * so whether it answers does not count.
 */
export function heating(zone: Zone): boolean {
  return zone.open;
}

/** Whether a zone's loops go by the clock alone: it is meant to have no room unit (owner, 24.12.2026). */
export function onDuty(zone: Zone): boolean {
  return zone.unit === null && zone.control === 'duty_cycle';
}

/** A share of the time, in %, as a reader sees it. */
export function percent(share: number): string {
  return `${Math.round(share)} %`;
}

/** A moment ahead, by its hour and how far it is from `now` (`null` while that is not known): "14:30, in 12 min". */
export function whenWords(at: number, now: number | null): string {
  return now === null ? clock(at) : `${clock(at)}, ${leftWords(at, now)}`;
}

/** What the loops of a zone on a duty cycle do, and until when, at `now`; `null` for any other zone. */
export function dutyWords(zone: Zone, now: number | null): string | null {
  if (!onDuty(zone)) return null;
  if (zone.channels === 0) return 'No loop is set to it yet';
  if (zone.regulation === null) return 'The coordinator with its loops has not told yet';
  const on = openMinutesOf(zone.share);
  if (on === 0) return 'Closed all the time';
  if (on === CYCLE_MIN) return 'Open all the time';
  const [state, next] = zone.open ? ['Open now', 'closes'] : ['Closed now', 'opens'];
  return zone.switchAt === null
    ? `${state}; the hour is not known while the clock is not set`
    : `${state}, ${next} at ${whenWords(zone.switchAt, now)}`;
}

/** How many of the zones with a room unit or on a duty cycle heat, in words; `null` with none to count. A zone with
 * neither is not controlled yet. */
export function heatingWords(zones: readonly Zone[]): string | null {
  const regulated = zones.filter((zone) => zone.unit !== null || onDuty(zone));
  if (regulated.length === 0) return null;
  const on = regulated.filter(heating).length;
  return on === 0 ? 'None heating' : `${on} of ${regulated.length} heating`;
}

/** A zone's name: its own, or its number from 1 where it has none. */
export function zoneName(zone: Zone): string {
  return zone.name ?? `Zone ${zone.zone + 1}`;
}

/** A device's name in the tree: a coordinator's own, where it has one; its zone's, where it is a zone's unit. */
export function deviceName(device: Device, zone: Zone | undefined): string {
  if (device.kind === 'coordinator')
    return device.name ?? (device.path === 'root' ? 'Root coordinator' : 'Coordinator');
  return zone ? zoneName(zone) : 'Room unit';
}

/** A coordinator within a sentence: by its name, or by where it is. */
export function coordinatorWords(device: Pick<Device, 'path' | 'name'>): string {
  if (device.name !== null) return device.name;
  return device.path === 'root' ? 'the root coordinator' : `the coordinator on ${pathWords(device.path)}`;
}

/** What each error flag (`ErrorFlags` in the spec) says of its device, in a reader's words. */
const ERRORS: Readonly<Record<string, string>> = {
  sensor_fault: 'A sensor of its own is faulty',
  nvm_fault: 'Cannot keep its settings: runs on defaults',
  supply_low: 'Its supply voltage is low',
  bus_errors: 'Garbled data on its line in the last minute',
  port_link: 'Nothing answers on a port set up for a device',
  port_incompatible: 'A device on one of its ports has firmware it cannot work with',
  update_failed: 'A firmware update failed at or below it',
  safe_mode: 'Kept restarting: in safe mode, on defaults',
  sensor_wrong: 'Its thermometer is not believed: far from its other sensors for an hour, or stuck for a day',
};

/** A device's error flags as sentences; a flag this page does not know by its name. */
export function errorWords(errors: readonly string[]): string {
  return errors.map((name) => ERRORS[name] ?? name.replaceAll('_', ' ')).join('. ');
}

/** When time alone opens or closes the loop of a zone with a room unit, and why that is; `null` where its room's
 * temperature does. */
export function switchWords(zone: Zone, now: number | null): string | null {
  if (onDuty(zone) || zone.switchAt === null) return null;
  const when = whenWords(zone.switchAt, now);
  if (zone.regulation === 'lost') return `${zone.open ? 'Closes' : 'Opens'} at ${when}`;
  return zone.open ? `Warm enough: closes at ${when}, as a loop opens for at least 15 min` : null;
}

/** What the failsafe does with a zone that has no reading to regulate on (§10.5); `null` where it regulates. */
export function failsafeWords(zone: Zone): string | null {
  switch (zone.regulation) {
    case 'lost':
      return `No temperature to go by: heating blind, on ${Math.round(zone.duty * 100)} % of the time`;
    case 'holding':
      return 'No new temperature for 5 min: going by the last one';
    case 'boot':
      return 'Just started: heating until the first readings come';
    case 'ok':
    case null:
      return null;
  }
}

/** A device's path as the tools write it: `root`, `port 2.1`. */
export function pathWords(path: string): string {
  return path === 'root' ? 'root' : `port ${path.replaceAll('-', '.')}`;
}
