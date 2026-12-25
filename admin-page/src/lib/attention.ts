// What in the house wants a look, worst first: the list the rooms' overview
// opens with, so that nobody reads every room to learn that all is well
// (docs/notes/admin-page.md, "The structure"). Each entry leads to the page
// that shows more.

import { certificateTrouble } from './certificate.ts';
import { errorWords, deviceName, failsafeWords, onDuty, pathWords, zoneName } from './format.ts';
import type { Device, Zone } from './messages.ts';
import { mqttTrouble } from './mqtt.ts';
import { type Route, type Section, sectionOf } from './route.ts';
import { drift } from './time.ts';
import { handWords } from './manifold.ts';
import { type House, ordered, zoneOf, zonesInOrder } from './tree.ts';
import { overview, updateTroubles } from './updates.ts';

/** How much an entry matters: heating runs on a failsafe; something is off but heating is right; to be set up. */
export type Severity = 'bad' | 'wait' | 'note';

/** What is wrong, in words, and how much it matters. */
export interface Trouble {
  severity: Severity;
  text: string;
}

/** One thing that wants a look. */
export interface Item extends Trouble {
  /** What it is about: a room's or a device's name. */
  about: string;
  /** Where more of it is shown. */
  route: Route;
}

/** What the failsafe's level means, where it is not `ok`. */
function level(zone: Zone): Trouble | null {
  const text = failsafeWords(zone);
  return text === null ? null : { severity: zone.regulation === 'lost' ? 'bad' : 'wait', text };
}

/** What is wrong with a zone's regulation, if anything; the worst first, a silent unit with its level. */
export function zoneTrouble(zone: Zone): Trouble | null {
  if (onDuty(zone)) {
    return zone.channels === 0 ? { severity: 'wait', text: 'No loop yet: give it a channel' } : null;
  }
  if (zone.unit === null) return { severity: 'wait', text: 'Not controlled yet: choose a room unit or a duty cycle' };
  const failsafe = level(zone);
  if (zone.stale) {
    const text = failsafe ? `Its room unit does not answer. ${failsafe.text}` : 'Its room unit does not answer';
    return { severity: 'bad', text };
  }
  if (failsafe) return failsafe;
  if (zone.condensationCapped) {
    return { severity: 'note', text: 'Very humid: the condensation guard is at its limit' };
  }
  if (zone.clamped) return { severity: 'note', text: 'Its setpoint lies outside its limits' };
  return null;
}

/** What is wrong with a device itself, if anything. A silent unit of a zone is its zone's trouble, not said twice. */
export function deviceTrouble(device: Device, zone: Zone | undefined): Trouble | null {
  if (device.stale) return zone ? null : { severity: 'bad', text: 'Does not answer' };
  if (device.errors.length > 0) return { severity: 'wait', text: errorWords(device.errors) };
  if (device.kind === 'room_unit' && !zone) return { severity: 'wait', text: 'In no room yet: choose its room' };
  return null;
}

/** How a device is: it answers, it answers and reports errors, or it is silent. */
export type Health = 'ok' | 'errors' | 'stale';

/** How a device is. */
export function health(device: Device): Health {
  if (device.stale) return 'stale';
  return device.errors.length > 0 ? 'errors' : 'ok';
}

/** A device's health, in words. */
export const HEALTH_WORDS: Record<Health, string> = {
  ok: 'Answers',
  errors: 'Reports errors',
  stale: 'Does not answer',
};

/**
 * Whether the list says each silent port of the coordinator at `path` already, so that its own `port_link` would say
 * the same again: a room's unit that does not answer is its room's line, a device the root holds and no longer hears
 * its own. Not so for a port set up for a device that was never found and is no room's, nor where the coordinator
 * did not tell its ports or the page finds none of them silent.
 */
function portsSaid(house: House, path: string): boolean {
  const board = house.boards.get(path);
  if (!board) return false;
  let silent = 0;
  for (const [i, mode] of board.ports.entries()) {
    const port = i + 1;
    if (board.uplink === port || (mode !== 'room_unit' && mode !== 'uplink_master')) continue;
    const at = path === 'root' ? String(port) : `${path}-${port}`;
    const device = house.devices.get(at);
    if (device && !device.stale) continue;
    const zone = zoneOf(house.zones, at);
    if (!(zone ? zone.stale : device !== undefined)) return false;
    silent += 1;
  }
  return silent > 0;
}

const ORDER: Record<Severity, number> = { bad: 0, wait: 1, note: 2 };

/** Everything that wants a look, the worst first: the rooms in their order, then the devices in the tree's. */
export function attention(house: House, clock: { utc: number | null; at: number } | null): Item[] {
  const items: Item[] = [];
  for (const zone of zonesInOrder(house.zones)) {
    const trouble = zoneTrouble(zone);
    const room = { about: zoneName(zone), route: { view: 'room', zone: zone.zone } } as const;
    if (trouble) items.push({ ...trouble, ...room });
    const text = handWords(house, zone);
    if (text) items.push({ severity: 'note', text, ...room });
  }
  for (const trouble of updateTroubles(house)) {
    items.push({ ...trouble, about: 'Update', route: { view: 'devices' } });
  }
  const halted = overview(house).phase === 'halted';
  for (const { device } of ordered(house.devices)) {
    const zone = zoneOf(house.zones, device.path);
    // A failed update raises a flag on every coordinator above it: the halt's line says it once, with the device's name.
    const said = device.kind === 'coordinator' && portsSaid(house, device.path);
    const errors = device.errors.filter(
      (error) => !(halted && error === 'update_failed') && !(said && error === 'port_link'),
    );
    const trouble = deviceTrouble({ ...device, errors }, zone);
    if (trouble) {
      // A unit in no room has no name of its own: its port tells it from another such one.
      const loose = device.kind === 'room_unit' && !zone;
      const about = loose ? `${deviceName(device, zone)} on ${pathWords(device.path)}` : deviceName(device, zone);
      items.push({ ...trouble, about, route: { view: 'device', path: device.path } });
    }
  }
  const root: Route = { view: 'device', path: 'root' };
  if (clock?.utc === null) {
    items.push({
      severity: 'wait',
      about: 'Root coordinator',
      text: 'Its clock is not set: no schedule runs',
      route: root,
    });
  } else {
    const off = drift(clock);
    if (off) items.push({ severity: 'note', about: 'Root coordinator', text: `Its clock is ${off}`, route: root });
  }
  const mqtt = house.mqtt && mqttTrouble(house.mqtt);
  if (mqtt) items.push({ severity: 'wait', about: 'MQTT', text: mqtt, route: { view: 'settings' } });
  const certificate = house.certificate && certificateTrouble(house.certificate, clock?.utc ?? null);
  if (certificate) items.push({ ...certificate, about: 'Certificate', route: { view: 'settings' } });
  // A stable sort: within a severity, the order above.
  return items.sort((a, b) => ORDER[a.severity] - ORDER[b.severity]);
}

/** The worst of `items`, `null` for none. */
export function worst(items: readonly Trouble[]): Severity | null {
  return items.reduce<Severity | null>(
    (w, item) => (w === null || ORDER[item.severity] < ORDER[w] ? item.severity : w),
    null,
  );
}

/**
 * What the tabs show from every view: on the rooms' the worst of all that wants a look, as its list has it; on the
 * devices' the worst of what is wrong with a device, the root's clock not set or an update, a room's silent unit too, which the list says as the
 * room's, and a port where nothing answers, though its room says it. Notes show nowhere.
 */
export function alarms(
  house: House,
  clock: { utc: number | null; at: number } | null,
): Partial<Record<Section, Severity | null>> {
  const items = attention(house, clock).filter((item) => item.severity !== 'note');
  const silent = [...house.devices.values()].some((device) => device.stale);
  // A silent port the list says as its room's is still a port where nothing answers, which Devices shows.
  const port = [...house.devices.values()].some((device) => device.errors.includes('port_link'));
  const devices = worst(items.filter((i) => sectionOf(i.route) === 'devices'));
  return {
    rooms: worst(items),
    devices: silent ? 'bad' : (devices ?? (port ? 'wait' : null)),
  };
}
