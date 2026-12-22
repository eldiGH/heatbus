// A coordinator's manifold (§6.2, §10.2, §10.6), as its page edits it: for each actuator channel the room whose loops
// it opens and closes, which way its actuators work and how long its loop is, and the least length kept open. The one
// place these are set. How long a room's loops are together follows from them.
//
// The root holds the wiring by room: the channels a room has on one coordinator. So a save is a message a room it
// changes, and one to the board for its least length; a room is on one coordinator at most, and comes here whole.

import type { Command } from './control.ts';
import { pathWords, zoneName } from './format.ts';
import { type ActuatorType, type Zone, channelsIn } from './messages.ts';
import { type Choice, has } from './place.ts';
import type { ZoneSettings } from './settings.ts';
import { type House, parent, zonesInOrder } from './tree.ts';

/** The most a length can be, m (`zone_length_0`, `min_open_length`). */
const MOST_METRES = 1000;

type RoomField = `room_${number}`;
type TypeField = `type_${number}`;
type LengthField = `length_${number}`;

/** A manifold as its form holds it: channels by their number from 0. */
export interface ManifoldForm {
  /** The least length of loops kept open, m, as typed; empty for none. */
  minOpen: string;
  /** The zone each channel serves; `null` for none. */
  [room: RoomField]: number | null;
  /** Which way each channel's actuators work; the house's way for one that serves none. */
  [type: TypeField]: ActuatorType;
  /** The length of each channel's loop, m, as typed; empty while unknown. It counts for nothing while the channel
   * serves no room, and is there again once it does. */
  [length: LengthField]: string;
}

/** The field of the zone that channel `channel` serves. */
export function roomField(channel: number): RoomField {
  return `room_${channel}`;
}

/** The field of which way channel `channel`'s actuators work. */
export function typeField(channel: number): TypeField {
  return `type_${channel}`;
}

/** The field of the length of channel `channel`'s loop. */
export function lengthField(channel: number): LengthField {
  return `length_${channel}`;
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

function lengthText(length: number | null): string {
  return length === null ? '' : String(length);
}

/** The length `metres` as the form holds it where 0 is none. */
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
    form[lengthField(channel)] = lengthText(zone?.lengths.get(channel) ?? null);
  }
  return form;
}

/** The form as the root and the board hold it once they took it. */
export function manifoldTaken(form: ManifoldForm): ManifoldForm {
  const taken: ManifoldForm = { ...form, minOpen: leastText(metres(form.minOpen) ?? null) };
  if (metres(form.minOpen) === undefined) taken.minOpen = form.minOpen;
  for (const channel of channelsOf(form)) taken[lengthField(channel)] = toldLength(form, channel);
  return taken;
}

/** The length of channel `channel`'s loop as the root tells it back: 0 is unknown, and one in use for no room has
 * none. What is no length is as it was typed. */
function toldLength(form: ManifoldForm, channel: number): string {
  const text = form[lengthField(channel)] ?? '';
  if (form[roomField(channel)] === null) return '';
  const length = metres(text);
  return length === undefined ? text : leastText(length);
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

/** What changes where the length of channel `channel`'s loop is typed as `text`. */
export function typeLength(channel: number, text: string): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[lengthField(channel)] = text;
  return change;
}

/** What changes where channel `channel` serves `room`, or none. Its actuators stay as they are, until it serves none;
 * its loop is the same whatever room it is said to heat. */
export function chooseRoom(house: House, channel: number, room: number | null): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[roomField(channel)] = room;
  if (room === null && house.actuators) change[typeField(channel)] = house.actuators;
  return change;
}

/** The channels of `form` that serve zone `zone`, or any where none is given. */
function serving(form: ManifoldForm, zone?: number): number[] {
  return channelsOf(form).filter((channel) => {
    const room = form[roomField(channel)] ?? null;
    return zone === undefined ? room !== null : room === zone;
  });
}

/** Whether a length on the form is none the root would take: one of a channel not in use counts for nothing. */
export function lengthsWrong(form: ManifoldForm): boolean {
  const texts = serving(form).map((channel) => form[lengthField(channel)] ?? '');
  return [form.minOpen, ...texts].some((text) => lengthError(text) !== null);
}

/** How long the loops on `channels` are together, `length` telling each one's, m: "115 m". One not known is said
 * rather than left out of a total that then reads as the whole. */
function together(channels: readonly number[], length: (channel: number) => number | null): string {
  const unknown = channels.filter((channel) => length(channel) === null);
  if (unknown.length === channels.length) return 'length not known';
  // In tenths, as the sum of fractions is not exact.
  const tenths = channels.reduce((sum, channel) => sum + Math.round((length(channel) ?? 0) * 10), 0);
  return `${tenths / 10} m${unknown.length === 0 ? '' : ` without ${channelWords(unknown)}`}`;
}

/** A room's loops on a manifold, for its summary. */
export interface RoomLoops {
  room: number;
  /** "Channels 1 and 2". */
  channels: string;
  /** "115 m", "60 m without channel 2", "Length not known". */
  length: string;
}

/** The loops of each room on `form`, as it is filled in: what the least length kept open is counted from (§10.6). */
export function roomLoops(form: ManifoldForm): RoomLoops[] {
  return roomsOn(form).map((room) => {
    const channels = serving(form, room);
    // 0 is unknown, and so is what is no length.
    const length = together(channels, (channel) => {
      const typed = metres(form[lengthField(channel)] ?? '') ?? 0;
      return typed > 0 ? typed : null;
    });
    return { room, channels: capital(channelWords(channels)), length: capital(length) };
  });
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

/** "channel 2", "channels 1, 2 and 3": `channels`, by their number from 0, counted from 1. */
function channelWords(channels: readonly number[]): string {
  const numbers = channels.map((channel) => channel + 1);
  const last = numbers.at(-1) ?? 0;
  return numbers.length < 2 ? `channel ${last}` : `channels ${numbers.slice(0, -1).join(', ')} and ${last}`;
}

/** Those of `mask`, as `channelWords` says them. */
export function maskWords(mask: number): string {
  return channelWords(channelsIn(mask));
}

function capital(words: string): string {
  return `${words.charAt(0).toUpperCase()}${words.slice(1)}`;
}

/** Where `zone`'s loops are, for its page, and the coordinator whose page sets them: the one its unit hangs on where it
 * has none yet. */
export function loopsOf(zone: Zone): { board: string; name: string; sub: string } {
  if (zone.channels === 0) {
    const board = (zone.unit && parent(zone.unit)) ?? 'root';
    return { board, name: 'No loops yet', sub: `Its channels are chosen on the page of ${boardWords(board)}` };
  }
  const length = together(channelsIn(zone.channels), (channel) => zone.lengths.get(channel) ?? null);
  return {
    board: zone.board,
    name: capital(maskWords(zone.channels)),
    sub: `On ${boardWords(zone.board)}, ${length}`,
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

/** What a channel of a zone's has: whether its actuators are of the other type than the house's, and how long its loop
 * is, m, 0 for unknown. */
interface Loop {
  other: boolean;
  length: number;
}

/** The channels of `form` that serve `zone`, `type` being the house's. */
function wired(form: ManifoldForm, zone: number, type: ActuatorType): Map<number, Loop> {
  return new Map(
    serving(form, zone).map((channel) => {
      const length = metres(form[lengthField(channel)] ?? '') ?? 0;
      return [channel, { other: form[typeField(channel)] !== type, length }];
    }),
  );
}

function sameLoops(a: ReadonlyMap<number, Loop>, b: ReadonlyMap<number, Loop>): boolean {
  return (
    a.size === b.size &&
    [...a].every(([channel, { other, length }]) => {
      const loop = b.get(channel);
      return loop?.other === other && loop.length === length;
    })
  );
}

function maskOf(channels: Iterable<number>): number {
  return [...channels].reduce((mask, channel) => mask | (1 << channel), 0) >>> 0;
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
  const changed = channelsOf(form).filter((channel) =>
    [roomField(channel), typeField(channel), lengthField(channel)].some((field) => field in change),
  );
  const rooms = new Set([form, before].flatMap((f) => changed.flatMap((channel) => f[roomField(channel)] ?? [])));

  // What each room has here as the messages come in: a channel on another coordinator is none.
  const now = new Map([...rooms].map((room) => [room, wired(before, room, type)]));
  const commands: Command[] = [];
  for (const room of rooms) {
    const gets = wired(form, room, type);
    if (sameLoops(now.get(room) ?? new Map<number, Loop>(), gets)) continue;
    const others = [...gets].filter(([, { other }]) => other).map(([channel]) => channel);
    const settings: ZoneSettings = {
      type: 'zone_settings',
      zone: room,
      board: path,
      channels: maskOf(gets.keys()),
      channels_other: maskOf(others),
    };
    // Said where one is known or typed: of a zone the feed tells nothing of, the root keeps what it has.
    const said = [...gets].some(([channel, { length }]) => length > 0 || lengthField(channel) in change);
    if (said) settings.lengths = [...gets.values()].map(({ length }) => length).join(' ');
    commands.push(settings);
    for (const loops of now.values()) for (const channel of gets.keys()) loops.delete(channel);
    now.set(room, gets);
  }
  const least = change.minOpen === undefined ? undefined : metres(change.minOpen);
  if (least !== undefined) commands.push({ type: 'board_settings', path, min_open: least ?? 0 });
  return commands;
}
