// Which room unit a room has (§10.2), as its page edits it; and a room unit found in no room, given one on its own page.
//
// A unit is in one room at most: the root moves one chosen here from the room that had it, so the form says which room
// loses it before it is saved. The room's loops are set on their coordinator's page (`lib/manifold.ts`).

import { pathWords, zoneName } from './format.ts';
import type { Zone } from './messages.ts';
import type { ZoneSettings } from './settings.ts';
import { type House, ordered, zonesInOrder } from './tree.ts';

/** How many zones a house can have (`heatbus_node::config::ZONES`). */
export const ZONES = 48;

/** Where a room is, as its form holds it. */
export interface PlaceForm {
  /** Its room unit's path; empty for none. */
  unit: string;
}

/** Where `zone` is. */
export function placeForm({ unit }: Zone): PlaceForm {
  return { unit: unit ?? '' };
}

/** The other room that has `unit` now. */
function holderOf(house: House, zone: Zone, unit: string): Zone | undefined {
  return unit === '' ? undefined : zonesInOrder(house.zones).find((z) => z.zone !== zone.zone && z.unit === unit);
}

/** Why `zone` cannot have `unit`; `null` where it can. A room left with neither a unit nor a name, this one or the one
 * that has the unit now, would be gone from the page, its week and limits waiting for the next of its number. */
export function unitError(house: House, zone: Zone, unit: string): string | null {
  if (unit === '' && zone.name === null) return 'A room without a unit needs a name: give it one first.';
  const holder = holderOf(house, zone, unit);
  return holder?.name === null
    ? `${zoneName(holder)} would be left with neither a unit nor a name: give it a name first.`
    : null;
}

/** The message that sets the fields of `change` for the zone numbered `zone`. */
export function placeSettings(zone: number, { unit }: Partial<PlaceForm>): ZoneSettings {
  return { type: 'zone_settings', zone, ...(unit === undefined ? {} : { unit: unit === '' ? null : unit }) };
}

/** A choice of a select: its value, and its words. */
export type Choice = readonly [value: string, words: string];

/** The room units `zone` can have, in the tree's order, each with the other room it is in; `chosen` among them, whether the
 * root holds it or not. */
export function unitChoices(house: House, zone: Zone, chosen: string): Choice[] {
  const units = ordered(house.devices).flatMap(({ device }) => (device.kind === 'room_unit' ? [device.path] : []));
  const choices = units.map((path): Choice => {
    const room = [...house.zones.values()].find((z) => z.unit === path);
    if (room?.zone === zone.zone) return [path, place(path)];
    return [path, `${place(path)}, ${room === undefined ? 'in no room' : `${zoneName(room)}’s`}`];
  });
  if (chosen !== '' && !units.includes(chosen)) choices.push([chosen, `${place(chosen)}, not found there`]);
  return [['', 'None'], ...choices];
}

/** `path` in words that begin a line. */
function place(path: string): string {
  const words = pathWords(path);
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Whether `mask` has channel `channel`: a mask has 32 bits. */
export function has(mask: number, channel: number): boolean {
  return ((mask >>> channel) & 1) === 1;
}

/** What saving `form` takes from another room; `null` for nothing. */
export function unitLoss(house: House, zone: Zone, form: PlaceForm): string | null {
  const had = holderOf(house, zone, form.unit);
  return had ? `${zoneName(had)} is left without a room unit.` : null;
}

/** The rooms a unit found in none can be given to without taking another's away: those without one. */
export function roomsWithoutUnit(house: House): Zone[] {
  return zonesInOrder(house.zones).filter((zone) => zone.unit === null);
}

/** The number a new room gets: the lowest that no room has, nor any channel serves; `null` where there is none, or
 * not all rooms were told yet. */
export function freeZone(house: House): number | null {
  if (house.confirming !== null) return null;
  const served = new Set(
    [...house.devices.values()].flatMap((device) => device.channels?.map(({ zone }) => zone) ?? []),
  );
  for (let zone = 0; zone < ZONES; zone += 1) if (!house.zones.has(zone) && !served.has(zone)) return zone;
  return null;
}
