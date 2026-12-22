// A coordinator's manifold (§6.2, §10.2, §10.6), as its page edits it: for each actuator channel the room whose loops
// it opens and closes and which way its actuators work, how long each room's loops are together, and the least length
// kept open. The one place these are set.
//
// The root holds the wiring by room: the channels a room has on one coordinator. So a save is a message a room it
// changes, and one to the board for its least length; a room is on one coordinator at most, and comes here whole.

import type { Command } from './control.ts';
import { pathWords, zoneName } from './format.ts';
import type { ActuatorType, Zone } from './messages.ts';
import { type Choice, has } from './place.ts';
import type { ZoneSettings } from './settings.ts';
import { type House, parent, zonesInOrder } from './tree.ts';

/** The most a length can be, m (`zone_loop_length`, `min_open_length`). */
const MOST_METRES = 1000;

type RoomField = `room_${number}`;
type TypeField = `type_${number}`;
type LoopsField = `loops_${number}`;

/** A manifold as its form holds it: channels by their number from 0, rooms by their zone's. */
export interface ManifoldForm {
  /** The least length of loops kept open, m, as typed; empty for none. */
  minOpen: string;
  /** The zone each channel serves; `null` for none. */
  [room: RoomField]: number | null;
  /** Which way each channel's actuators work; the house's way for one that serves none. */
  [type: TypeField]: ActuatorType;
  /** The length of each room's loops together, m, as typed; empty while unknown. Of every room, as any can come here. */
  [loops: LoopsField]: string;
}

/** The field of the zone that channel `channel` serves. */
export function roomField(channel: number): RoomField {
  return `room_${channel}`;
}

/** The field of which way channel `channel`'s actuators work. */
export function typeField(channel: number): TypeField {
  return `type_${channel}`;
}

/** The field of the length of zone `zone`'s loops. */
export function loopsField(zone: number): LoopsField {
  return `loops_${zone}`;
}

/** The two types, in words. */
export const TYPES: readonly (readonly [ActuatorType, string])[] = [
  ['normally_open', 'Normally open'],
  ['normally_closed', 'Normally closed'],
];

/** The other type than `type`. */
function otherType(type: ActuatorType): ActuatorType {
  return type === 'normally_open' ? 'normally_closed' : 'normally_open';
}

/** The length typed as `text`, m: `null` for none, `undefined` for what is no length. A comma is a point. */
export function metres(text: string): number | null | undefined {
  const typed = text.trim().replace(',', '.');
  if (typed === '') return null;
  const length = /^\d{1,4}(\.\d?)?$/.test(typed) ? Number(typed) : NaN;
  return length <= MOST_METRES ? length : undefined;
}

/** Why the root would not take the length typed as `text`; `null` where it would. */
export function lengthError(text: string): string | null {
  return metres(text) === undefined ? `A length in metres, up to ${MOST_METRES}, such as 82.5.` : null;
}

/** `text` as the root tells it back; what is no length as it is. */
function told(text: string): string {
  const length = metres(text);
  return length === undefined ? text : lengthText(length);
}

function lengthText(length: number | null): string {
  return length === null ? '' : String(length);
}

/** The least length `metres` as the form holds it: 0 is none. */
function leastText(metres: number | null): string {
  return metres === 0 ? '' : lengthText(metres);
}

/** The room of channel `channel` of the coordinator at `path`: a zone neither named nor with a unit is not on the
 * feed, and only the board's channel tells of it. */
function roomOf(house: House, path: string, channel: number): number | null {
  const room = zonesInOrder(house.zones).find((zone) => zone.board === path && has(zone.channels, channel));
  if (room) return room.zone;
  const zone = house.devices.get(path)?.channels?.[channel]?.zone ?? null;
  return zone === null || house.zones.has(zone) ? null : zone;
}

/** The manifold of the coordinator at `path`; `null` while the feed has not told all of it. */
export function manifoldForm(house: House, path: string): ManifoldForm | null {
  const channels = house.devices.get(path)?.channels;
  const { actuators: type } = house;
  if (!channels || !type || house.confirming !== null) return null;
  const form: ManifoldForm = { minOpen: leastText(house.boards.get(path)?.minOpen ?? null) };
  for (const [channel, { nc }] of channels.entries()) {
    const room = roomOf(house, path, channel);
    form[roomField(channel)] = room;
    const zone = room === null ? undefined : house.zones.get(room);
    const other = zone ? has(zone.other, channel) : room !== null && nc !== (type === 'normally_closed');
    form[typeField(channel)] = other ? otherType(type) : type;
  }
  for (const zone of house.zones.values()) form[loopsField(zone.zone)] = lengthText(zone.loops);
  return form;
}

/** The form as the root and the board hold it once they took it. */
export function manifoldTaken(form: ManifoldForm): ManifoldForm {
  const taken: ManifoldForm = { ...form, minOpen: leastText(metres(form.minOpen) ?? null) };
  if (metres(form.minOpen) === undefined) taken.minOpen = form.minOpen;
  for (const key of Object.keys(form)) if (isLoops(key)) taken[key] = told(form[key] ?? '');
  return taken;
}

function isLoops(key: string): key is LoopsField {
  return key.startsWith('loops_');
}

/** The channels of `form`, by number. */
export function channelsOf(form: ManifoldForm): number[] {
  return Object.keys(form).flatMap((key) => (key.startsWith('room_') ? [Number(key.slice('room_'.length))] : []));
}

/** The zones that `form`'s channels serve, each once, in the order of their first channel. */
export function roomsOn(form: ManifoldForm): number[] {
  return [...new Set(channelsOf(form).flatMap((channel) => form[roomField(channel)] ?? []))];
}

/** `form` with the fields of `change`. */
function merged(form: ManifoldForm, change: Partial<ManifoldForm>): ManifoldForm {
  return Object.assign({ ...form }, change);
}

/** What changes where channel `channel` has actuators of `type`. */
export function chooseType(channel: number, type: ActuatorType): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[typeField(channel)] = type;
  return change;
}

/** What changes where the length of zone `zone`'s loops is typed as `text`. */
export function typeLoops(zone: number, text: string): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[loopsField(zone)] = text;
  return change;
}

/** What changes where `form`'s channel `channel` serves `room`, or none. Its actuators stay as they are, until it
 * serves none; and a room no longer here takes back what was typed of its loops, which nothing shows any more. */
export function chooseRoom(
  house: House,
  form: ManifoldForm,
  channel: number,
  room: number | null,
): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[roomField(channel)] = room;
  if (room === null && house.actuators) change[typeField(channel)] = house.actuators;
  const left = form[roomField(channel)] ?? null;
  const zone = left === null ? undefined : house.zones.get(left);
  if (zone && !roomsOn(merged(form, change)).includes(zone.zone)) {
    change[loopsField(zone.zone)] = lengthText(zone.loops);
  }
  return change;
}

/** Whether a length on the form is none the root would take: one of a room not here counts for nothing. */
export function lengthsWrong(form: ManifoldForm): boolean {
  return [form.minOpen, ...roomsOn(form).map((room) => form[loopsField(room)] ?? '')].some(
    (text) => lengthError(text) !== null,
  );
}

/** Zone `zone`'s name; its number where the feed tells nothing of it. */
export function roomName(house: House, zone: number): string {
  const room = house.zones.get(zone);
  return room ? zoneName(room) : `Zone ${zone + 1}`;
}

/** The coordinator at `path`, within a sentence. */
export function boardWords(path: string): string {
  return path === 'root' ? 'the root coordinator' : `the coordinator on ${pathWords(path)}`;
}

/** The rooms a channel of the coordinator at `path` can serve, `chosen` among them; one whose loops are on another
 * coordinator says so. */
export function roomChoices(house: House, path: string, chosen: number | null): Choice[] {
  const rooms = zonesInOrder(house.zones).map((zone): Choice => {
    const away = zone.board !== path && zone.channels !== 0;
    return [String(zone.zone), `${zoneName(zone)}${away ? `, now on ${boardWords(zone.board)}` : ''}`];
  });
  if (chosen !== null && !house.zones.has(chosen)) rooms.push([String(chosen), roomName(house, chosen)]);
  return [['', 'Not in use'], ...rooms];
}

/** "channel 2", "channels 1, 2 and 3": those of `mask`, counted from 1. */
export function maskWords(mask: number): string {
  const channels = Array.from({ length: 32 }, (_, channel) => channel).flatMap((c) => (has(mask, c) ? [c + 1] : []));
  const last = channels.at(-1) ?? 0;
  return channels.length < 2 ? `channel ${last}` : `channels ${channels.slice(0, -1).join(', ')} and ${last}`;
}

/** Where `zone`'s loops are, for its page, and the coordinator whose page sets them: the one its unit hangs on where it
 * has none yet. */
export function loopsOf(zone: Zone): { board: string; name: string; sub: string } {
  if (zone.channels === 0) {
    const board = (zone.unit && parent(zone.unit)) ?? 'root';
    return { board, name: 'No loops yet', sub: `Its channels are chosen on the page of ${boardWords(board)}` };
  }
  const words = maskWords(zone.channels);
  return {
    board: zone.board,
    name: `${words.charAt(0).toUpperCase()}${words.slice(1)}`,
    sub: `On ${boardWords(zone.board)}, ${zone.loops === null ? 'loops of unknown length' : `${zone.loops} m of loops`}`,
  };
}

/** What saving `form` for the coordinator at `path` takes from the rooms, a sentence each. */
export function manifoldLosses(house: House, path: string, form: ManifoldForm): string[] {
  const here = new Set(roomsOn(form));
  return zonesInOrder(house.zones).flatMap((zone) => {
    if (zone.channels === 0) return [];
    if (zone.board === path) {
      return here.has(zone.zone) ? [] : [`${zoneName(zone)} is left without a channel: nothing heats it.`];
    }
    if (!here.has(zone.zone)) return [];
    const were = maskWords(zone.channels);
    return [`${zoneName(zone)} leaves ${boardWords(zone.board)}: it no longer has ${were} there.`];
  });
}

/** The channels a zone has on one coordinator, and those of them of the other type than the house's. */
interface Wired {
  channels: number;
  other: number;
}

/** The channels of `form` that serve `zone`, `type` being the house's. */
function wired(form: ManifoldForm, zone: number, type: ActuatorType): Wired {
  const bits = channelsOf(form).filter((channel) => form[roomField(channel)] === zone);
  const mask = (channels: number[]) => channels.reduce((all, channel) => all | (1 << channel), 0) >>> 0;
  return { channels: mask(bits), other: mask(bits.filter((channel) => form[typeField(channel)] !== type)) };
}

/**
 * The messages that set `change` on the manifold of the coordinator at `path`, in their order. The root takes a
 * channel given to a room from the one that had it, so the rooms that get one come first, and one that only loses
 * what they took needs no message. The board's own length is last: it alone needs the board to answer.
 * `null` while the feed has not told all of the manifold.
 */
export function manifoldCommands(house: House, path: string, change: Partial<ManifoldForm>): Command[] | null {
  const before = manifoldForm(house, path);
  const { actuators: type } = house;
  if (!before || !type) return null;
  const form = merged(before, change);
  const changed = channelsOf(form).filter((channel) => roomField(channel) in change || typeField(channel) in change);
  const rooms = new Set([form, before].flatMap((f) => changed.flatMap((channel) => f[roomField(channel)] ?? [])));
  for (const key of Object.keys(change)) if (isLoops(key)) rooms.add(Number(key.slice('loops_'.length)));

  // What each room has as the messages come in.
  const now = new Map<number, Wired>();
  for (const room of rooms) {
    const zone = house.zones.get(room);
    // Its channels on another coordinator are none here.
    const elsewhere = zone !== undefined && zone.board !== path;
    now.set(room, elsewhere ? { channels: 0, other: 0 } : wired(before, room, type));
  }
  const commands: Command[] = [];
  for (const room of rooms) {
    const settings: ZoneSettings = { type: 'zone_settings', zone: room };
    const [had, gets] = [now.get(room), wired(form, room, type)];
    if (had?.channels !== gets.channels || had.other !== gets.other) {
      Object.assign(settings, { board: path, channels: gets.channels, channels_other: gets.other });
      for (const [other, { channels, other: apart }] of now) {
        now.set(other, { channels: (channels & ~gets.channels) >>> 0, other: (apart & ~gets.channels) >>> 0 });
      }
      now.set(room, gets);
    }
    const loops = change[loopsField(room)];
    const length = loops === undefined ? undefined : metres(loops);
    if (length !== undefined) settings.loops = length;
    if (Object.keys(settings).length > 2) commands.push(settings);
  }
  const least = change.minOpen === undefined ? undefined : metres(change.minOpen);
  if (least !== undefined) commands.push({ type: 'board_settings', path, min_open: least ?? 0 });
  return commands;
}
