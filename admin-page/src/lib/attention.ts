// What in the house wants a look, worst first: the list the rooms' overview
// opens with, so that nobody reads every room to learn that all is well
// (docs/notes/admin-page.md, "The structure"). Each entry leads to the page
// that shows more.

import { errorWords, deviceName, zoneName } from './format.ts';
import type { Device, Zone } from './messages.ts';
import type { Route } from './route.ts';
import { drift } from './time.ts';
import { type House, ordered, zoneOf, zonesInOrder } from './tree.ts';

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
function level(regulation: Zone['regulation']): Trouble | null {
  switch (regulation) {
    case 'lost':
      return { severity: 'bad', text: 'No reading for 30 min: a safe share of the time open' };
    case 'holding':
      return { severity: 'wait', text: 'No reading for 5 min: regulating on the last one' };
    case 'boot':
      return { severity: 'wait', text: 'Starting: open until the first readings' };
    case 'ok':
    case null:
      return null;
  }
}

/** What is wrong with a zone's regulation, if anything; the worst first, a silent unit with its level. */
export function zoneTrouble(zone: Zone): Trouble | null {
  if (zone.unit === null) return { severity: 'note', text: 'No room unit yet' };
  const failsafe = level(zone.regulation);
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
  if (device.errors.length > 0) return { severity: 'wait', text: `Reports ${errorWords(device.errors)}` };
  if (device.kind === 'room_unit' && !zone) return { severity: 'note', text: 'A room unit in no room yet' };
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

const ORDER: Record<Severity, number> = { bad: 0, wait: 1, note: 2 };

/** Everything that wants a look, the worst first: the rooms in their order, then the devices in the tree's. */
export function attention(house: House, clock: { utc: number | null; at: number } | null): Item[] {
  const items: Item[] = [];
  for (const zone of zonesInOrder(house.zones)) {
    const trouble = zoneTrouble(zone);
    if (trouble) items.push({ ...trouble, about: zoneName(zone), route: { view: 'room', zone: zone.zone } });
  }
  for (const { device } of ordered(house.devices)) {
    const zone = zoneOf(house.zones, device.path);
    const trouble = deviceTrouble(device, zone);
    if (trouble) {
      items.push({ ...trouble, about: deviceName(device, zone), route: { view: 'device', path: device.path } });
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
