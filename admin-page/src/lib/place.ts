// Which room unit a room has (§10.2), as its page edits it; and a room unit found in no room, given one on its own page.
//
// A unit is in one room at most: the root moves one chosen here from the room that had it, so the form says which room
// loses it before it is saved. The room's loops are set on their coordinator's page (`lib/manifold.ts`).

import type { Command } from './control.ts';
import { onDuty, pathWords, zoneName } from './format.ts';
import { encodeLayout, only } from './layout.ts';
import type { Zone } from './messages.ts';
import { type ZoneSettings, zoneSettings } from './settings.ts';
import { followCommand, followed } from './shared.ts';
import { type House, ordered, zonesInOrder } from './tree.ts';
import { BLANK, weekCommand } from './week.ts';

/** How many zones a house can have (`heatbus_node::config::ZONES`). */
export const ZONES = 48;

/** The choice of no unit on purpose, in the place of a unit's path: a duty cycle opens and closes the loops. */
export const DUTY = 'duty';

/** What controls a room, as its form holds it. */
export interface PlaceForm {
  /** Its room unit's path, `DUTY`, or empty where nothing was chosen yet. */
  unit: string;
  /** The share of the time its loops are open on a duty cycle, %. */
  share: number;
}

/** What controls `zone`. */
export function placeForm(zone: Zone): PlaceForm {
  return { unit: onDuty(zone) ? DUTY : (zone.unit ?? ''), share: zone.share };
}

/** The other room that has `unit` now. */
function holderOf(house: House, zone: Zone, unit: string): Zone | undefined {
  return unit === '' ? undefined : zonesInOrder(house.zones).find((z) => z.zone !== zone.zone && z.unit === unit);
}

/** Why `zone` cannot have `unit`; `null` where it can. A room left with neither a unit nor a name, this one or the one
 * that has the unit now, would be gone from the page, its week and limits waiting for the next of its number. */
export function unitError(house: House, zone: Zone, unit: string): string | null {
  if ((unit === '' || unit === DUTY) && zone.name === null)
    return 'A room without a unit needs a name: give it one first.';
  const holder = holderOf(house, zone, unit);
  return holder?.name === null
    ? `${zoneName(holder)} would be left with neither a unit nor a name: give it a name first.`
    : null;
}

/** The message that sets the fields of `change` for the zone numbered `zone`. */
export function placeSettings(zone: number, { unit, share }: Partial<PlaceForm>): ZoneSettings {
  const duty = unit === DUTY;
  return {
    type: 'zone_settings',
    zone,
    ...(unit === undefined
      ? {}
      : { unit: duty || unit === '' ? null : unit, control: duty ? 'duty_cycle' : 'room_unit' }),
    ...(share === undefined ? {} : { share }),
  };
}

/** A choice of a select: its value, and its words. */
export type Choice = readonly [value: string, words: string];

/** What can control `zone`: the room units, in the tree's order, each with the other room it is in; `chosen` among
 * them, whether the root holds it or not; a duty cycle; or nothing yet. */
export function unitChoices(house: House, zone: Zone, chosen: string): Choice[] {
  const units = ordered(house.devices).flatMap(({ device }) => (device.kind === 'room_unit' ? [device.path] : []));
  const choices = units.map((path): Choice => {
    const room = [...house.zones.values()].find((z) => z.unit === path);
    if (room?.zone === zone.zone) return [path, place(path)];
    return [path, `${place(path)}, ${room === undefined ? 'in no room' : `${zoneName(room)}’s`}`];
  });
  if (chosen !== '' && chosen !== DUTY && !units.includes(chosen))
    choices.push([chosen, `${place(chosen)}, not found there`]);
  return [...choices, [DUTY, 'Duty cycle'], ['', 'Not chosen yet']];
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

/** A room a unit found in none can be given to, in words: with `lost`, one whose own unit is not found where it was. */
export interface Vacancy {
  zone: Zone;
  lost: boolean;
}

/** The rooms a unit found in none can be given to without taking another's away: those whose unit is not found
 * where it was, as a unit moved to another port leaves its room (the root knows a unit by its port), then those that
 * have none. */
export function roomsWithoutUnit(house: House): Vacancy[] {
  const zones = zonesInOrder(house.zones);
  const lost = zones.filter((zone) => zone.unit !== null && !house.devices.has(zone.unit));
  // One meant to have none comes last.
  const none = zones.filter((zone) => zone.unit === null).sort((a, b) => Number(onDuty(a)) - Number(onDuty(b)));
  return [...lost.map((zone) => ({ zone, lost: true })), ...none.map((zone) => ({ zone, lost: false }))];
}

/** A room to give a unit to, as a choice says it. */
export function vacancyWords({ zone, lost }: Vacancy): string {
  if (onDuty(zone)) return `${zoneName(zone)}, now on a duty cycle`;
  return lost ? `${zoneName(zone)}, whose unit is not found` : zoneName(zone);
}

/** What takes a room out of use: its name and unit gone, its channels free, and the rest of its settings as a new
 * room's. */
function outOfUse(zone: Zone): ZoneSettings {
  return {
    ...zoneSettings(zone.zone, { name: '' }),
    unit: null,
    board: zone.board,
    channels: 0,
    lengths: '',
    min: 'default',
    max: 'default',
    guard: 'default',
    guard_margin: 'default',
    guard_max: 'default',
    wall_hold: 'default',
    wall_min: 'default',
    wall_max: 'default',
    normal: 'default',
    control: 'default',
    share: 'default',
  };
}

/**
 * What removes a room, in the order to ask it: its week emptied and its place in the rooms' groups given up, as both
 * are kept by the zone's number and the next room of that number would have them; then the room itself, last: where
 * one of the others fails the room is still there, without its week or its group, to be removed again.
 */
export function removal(house: House, zone: Zone): Command[] {
  // Out of the shared week it follows, first: that would shape the next room of its number.
  const follows = followed(house.weeks, zone.zone) !== null;
  const commands = [...(follows ? [followCommand(zone.zone, null)] : []), weekCommand(zone.zone, BLANK)];
  if (house.layout?.some((group) => group.zones.includes(zone.zone))) {
    const known = new Set([...house.zones.keys()].filter((number) => number !== zone.zone));
    commands.push({ type: 'layout', layout: encodeLayout(only(house.layout, known)) });
  }
  return [...commands, outOfUse(zone)];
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
