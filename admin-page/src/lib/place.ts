// Where a room is in the house (§10.2), as its page edits it: its room unit, and its loops: the coordinator whose
// actuator channels they are on, those channels, which way each one's actuators work, and the loops' length. And a
// room unit found in no room, given one on its own page.
//
// A unit is in one room at most, and so is a channel: the root moves one chosen here from the room that had it, so
// the form says which room loses what before it is saved.

import { pathWords, zoneName } from './format.ts';
import type { ActuatorType, Zone } from './messages.ts';
import type { ZoneSettings } from './settings.ts';
import { type House, ordered, zonesInOrder } from './tree.ts';

/** How many zones a house can have (`heatbus_node::config::ZONES`). */
export const ZONES = 48;
/** The most a room's loops can be together, m (`zone_loop_length`). */
const MOST_LOOPS = 1000;

/** Where a room is, as its form holds it. */
export interface PlaceForm {
  /** Its room unit's path; empty for none. */
  unit: string;
  /** The coordinator its loops' channels are on. */
  board: string;
  /** Those channels, bit c for channel c; 0 for none. */
  channels: number;
  /** Those of them whose actuators are of the other type than the house's. */
  other: number;
  /** Its loops' length together, m, as typed; empty while unknown. */
  loops: string;
}

/** Where `zone` is. */
export function placeForm({ unit, board, channels, other, loops }: Zone): PlaceForm {
  return { unit: unit ?? '', board, channels, other, loops: loops === null ? '' : String(loops) };
}

/** The length typed as `text`, m: `null` for none, `undefined` for what is no length. A comma is a point. */
export function metres(text: string): number | null | undefined {
  const typed = text.trim().replace(',', '.');
  if (typed === '') return null;
  const length = /^\d{1,4}(\.\d?)?$/.test(typed) ? Number(typed) : NaN;
  return length <= MOST_LOOPS ? length : undefined;
}

/** The form as the root holds it once it took it. */
export function placeTaken(form: PlaceForm): PlaceForm {
  const loops = metres(form.loops);
  return loops === undefined ? form : { ...form, loops: loops === null ? '' : String(loops) };
}

/** Why the root would not take the length typed as `text`; `null` where it would. */
export function loopsError(text: string): string | null {
  return metres(text) === undefined ? `A length in metres, up to ${MOST_LOOPS}, such as 82.5.` : null;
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

/** The message that sets the fields of `change` for the zone numbered `zone`. A length that is none is left out. */
export function placeSettings(zone: number, change: Partial<PlaceForm>): ZoneSettings {
  const { unit, other, loops, ...same } = change;
  const length = loops === undefined ? undefined : metres(loops);
  return {
    type: 'zone_settings',
    zone,
    ...same,
    ...(unit === undefined ? {} : { unit: unit === '' ? null : unit }),
    ...(other === undefined ? {} : { channels_other: other }),
    ...(length === undefined ? {} : { loops: length }),
  };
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

/** The coordinators a room's loops can be on, in the tree's order; `chosen` among them, held or not. */
export function boardChoices(house: House, chosen: string): Choice[] {
  const boards = ordered(house.devices).flatMap(({ device }) => (device.kind === 'coordinator' ? [device] : []));
  const choices = boards.map(({ path }): Choice => [path, path === 'root' ? 'Root coordinator' : place(path)]);
  const held = boards.some(({ path }) => path === chosen);
  return held ? choices : [...choices, [chosen, `${place(chosen)}, not found there`]];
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

/** `mask` with channel `channel`, or without it. */
function withChannel(mask: number, channel: number, on: boolean): number {
  const bit = 1 << channel;
  return (on ? mask | bit : mask & ~bit) >>> 0;
}

/** One actuator channel as a room's form offers it. */
export interface ChannelChoice {
  channel: number;
  /** Whether the form has it. */
  chosen: boolean;
  /** The other room it is in now, by name; `null` for none. */
  taken: string | null;
}

/** The room numbered `zone`, by name: one the feed tells nothing of has none. */
function roomName(house: House, zone: number): string {
  const room = house.zones.get(zone);
  return room ? zoneName(room) : `Zone ${zone + 1}`;
}

/** The channels of the coordinator `form` has chosen: its board's, and any the form has beyond them, as while the
 * root does not hold that coordinator. */
export function channelChoices(house: House, zone: Zone, form: PlaceForm): ChannelChoice[] {
  const board = house.devices.get(form.board)?.channels ?? [];
  const count = Math.max(board.length, 32 - Math.clz32(form.channels));
  return Array.from({ length: count }, (_, channel) => {
    const holder = board[channel]?.zone ?? null;
    const taken = holder === null || holder === zone.zone ? null : roomName(house, holder);
    return { channel, chosen: has(form.channels, channel), taken };
  });
}

/** What changes where the coordinator `board` is chosen: another's channels are others, and `zone`'s own are back
 * with its own. */
export function chooseBoard(zone: Zone, board: string): Partial<PlaceForm> {
  const own = board === zone.board;
  return { board, channels: own ? zone.channels : 0, other: own ? zone.other : 0 };
}

/** What changes where `form`'s channel `channel` is chosen, or no more. A channel chosen is of the house's type. */
export function chooseChannel(form: PlaceForm, channel: number, on: boolean): Partial<PlaceForm> {
  return { channels: withChannel(form.channels, channel, on), other: withChannel(form.other, channel, false) };
}

/** The other type than `type`. */
function otherType(type: ActuatorType): ActuatorType {
  return type === 'normally_open' ? 'normally_closed' : 'normally_open';
}

/** Which way the actuators of `form`'s channel `channel` work, `house` being the house's type. */
export function typeOf(form: PlaceForm, channel: number, house: ActuatorType): ActuatorType {
  return has(form.other, channel) ? otherType(house) : house;
}

/** What changes where `form`'s channel `channel` has actuators of `type`, `house` being the house's. */
export function chooseType(
  form: PlaceForm,
  channel: number,
  type: ActuatorType,
  house: ActuatorType,
): Partial<PlaceForm> {
  return { other: withChannel(form.other, channel, type !== house) };
}

/** The two types, in words. */
export const TYPES: readonly (readonly [ActuatorType, string])[] = [
  ['normally_open', 'Normally open'],
  ['normally_closed', 'Normally closed'],
];

/** What saving `form` takes from other rooms, a sentence each. */
export function losses(house: House, zone: Zone, form: PlaceForm): string[] {
  const said: string[] = [];
  const had = holderOf(house, zone, form.unit);
  if (had) said.push(`${zoneName(had)} is left without a room unit.`);
  const taken = new Map<string, number[]>();
  for (const { channel, chosen, taken: from } of channelChoices(house, zone, form)) {
    if (chosen && from !== null) taken.set(from, [...(taken.get(from) ?? []), channel + 1]);
  }
  for (const [name, channels] of taken) {
    said.push(`${name} loses channel${channels.length > 1 ? 's' : ''} ${channels.join(' and ')}.`);
  }
  return said;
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
