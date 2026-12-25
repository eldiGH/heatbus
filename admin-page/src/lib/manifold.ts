// A coordinator's manifold (§6.2, §10.2, §10.6), as its page edits it: for each actuator channel the room whose loops
// it opens and closes, which way its actuators work and how long its loop is, and the least length kept open. The one
// place these are set. How long a room's loops are together follows from them.
//
// The root holds the wiring by room: the channels a room has on one coordinator. So a save is a message a room it
// changes, and one to the board for its least length; a room is on one coordinator at most, and comes here whole.

import type { Command } from './control.ts';
import { coordinatorWords, zoneName } from './format.ts';
import { type Channel, type ActuatorType, type Zone, channelsIn } from './messages.ts';
import { type Choice, has } from './place.ts';
import type { ZoneSettings } from './settings.ts';
import { clock } from './time.ts';
import { type House, parent, zonesInOrder } from './tree.ts';

/** The most a length can be, m (`zone_length_0`, `min_open_length`). */
const MOST_METRES = 1000;

/** Which way a channel's actuators work: as the house's setting says, whatever that is, or a way of their own. */
export type ChannelType = 'house' | ActuatorType;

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
  [type: TypeField]: ChannelType;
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

/** What a channel's actuators can be, in words, where the house's are `type`: "Default" is the settings' "Default
 * type" (`views/Actuators.svelte`). */
export function typeChoices(type: ActuatorType | null): readonly (readonly [ChannelType, string])[] {
  const house = TYPES.find(([value]) => value === type)?.[1].toLowerCase();
  return [['house', house === undefined ? 'Default' : `Default (${house})`], ...TYPES];
}

/** Which way channel `channel` of `zone` works: its own way where it has one. */
function typeIn(zone: Zone, channel: number): ChannelType {
  if (has(zone.nc, channel)) return 'normally_closed';
  return has(zone.no, channel) ? 'normally_open' : 'house';
}

/** Which way a channel works of a zone the feed tells nothing of: the board tells only that it is NC, or not, so one
 * with a way of its own that is the house's too reads as the house. */
function typeTold(nc: boolean, house: ActuatorType): ChannelType {
  const told = nc ? 'normally_closed' : 'normally_open';
  return told === house ? 'house' : told;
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
    form[typeField(channel)] = zone ? typeIn(zone, channel) : room === null ? 'house' : typeTold(nc, type);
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
export function chooseType(channel: number, type: ChannelType): Partial<ManifoldForm> {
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
export function chooseRoom(channel: number, room: number | null): Partial<ManifoldForm> {
  const change: Partial<ManifoldForm> = {};
  change[roomField(channel)] = room;
  if (room === null) change[typeField(channel)] = 'house';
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
  return `${tenths / 10}\u00a0m${unknown.length === 0 ? '' : ` without ${channelWords(unknown)}`}`;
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

/** The coordinator at `path`, within a sentence: by its name, where it has one. */
export function boardWords(house: House, path: string): string {
  return coordinatorWords({ path, name: house.devices.get(path)?.name ?? null });
}

/** The rooms a channel of the coordinator at `path` can serve, `chosen` among them; one whose loops are on another
 * coordinator says so. */
export function roomChoices(house: House, path: string, chosen: number | null): Choice[] {
  const rooms = zonesInOrder(house.zones).map((zone): Choice => {
    const away = zone.board !== path && zone.channels !== 0;
    return [String(zone.zone), `${zoneName(zone)}${away ? `, now on ${boardWords(house, zone.board)}` : ''}`];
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

/** The same, to begin a line with. */
export function roomChannels(mask: number): string {
  return capital(maskWords(mask));
}

function capital(words: string): string {
  return `${words.charAt(0).toUpperCase()}${words.slice(1)}`;
}

/** Where `zone`'s loops are, for its page, and the coordinator whose page sets them: the one its unit hangs on where it
 * has none yet. */
export function loopsOf(house: House, zone: Zone): { board: string; name: string; sub: string } {
  if (zone.channels === 0) {
    const board = (zone.unit && parent(zone.unit)) ?? 'root';
    return {
      board,
      name: 'Floor loops',
      sub: `None yet: its channels are chosen on the page of ${boardWords(house, board)}`,
    };
  }
  const length = together(channelsIn(zone.channels), (channel) => zone.lengths.get(channel) ?? null);
  return {
    board: zone.board,
    name: 'Floor loops',
    sub: `${capital(maskWords(zone.channels))} on the manifold of ${boardWords(house, zone.board)}, ${length}`,
  };
}

/** What is opened or closed by hand on the coordinator with `zone`'s loops, as far as it touches them; `null` where
 * nothing does. */
export function byHand(house: House, zone: Zone): Channel['test'] {
  const board = house.devices.get(zone.board);
  if (!board || board.stale) return null;
  return channelsIn(zone.channels).reduce<Channel['test']>(
    (test, ch) => test ?? board.channels?.[ch]?.test ?? null,
    null,
  );
}

/** Which of `zone`'s loops are opened or closed by hand, and until when, in a sentence: "Its loops are closed by hand
 * until 14:30". `null` where none is. */
export function handWords(house: House, zone: Zone): string | null {
  const test = byHand(house, zone);
  if (test === null) return null;
  const channels = house.devices.get(zone.board)?.channels ?? [];
  const all = channelsIn(zone.channels);
  const tested = all.filter((channel) => channels[channel]?.test);
  const one = tested.length === 1;
  const what = tested.length === all.length ? `Its loop${one ? '' : 's'}` : capital(channelWords(tested));
  const way = tested.some((channel) => channels[channel]?.valve !== 'closed') ? 'opened' : 'closed';
  return `${what} ${one ? 'is' : 'are'} ${way} by hand${test.until === null ? '' : ` until ${clock(test.until)}`}`;
}

/** Whether all of `zone`'s loops are opened (`true`) or closed by hand, whatever it needs; `null` where one is not. */
export function handState(house: House, zone: Zone): boolean | null {
  if (byHand(house, zone) === null) return null;
  const board = house.devices.get(zone.board)?.channels ?? [];
  const loops = channelsIn(zone.channels).map((channel) => board[channel]);
  return loops.every((loop) => loop?.test) ? loops.some((loop) => loop?.valve !== 'closed') : null;
}

/** Whether `zone`'s loops are open now, in words, and whether any is; `null` with no loops, or where their board tells
 * no channels or does not answer: what it last told is not what they do now. */
export function loopsState(house: House, zone: Zone): { words: string; open: boolean } | null {
  const on = house.devices.get(zone.board);
  const board = on?.stale ? null : on?.channels;
  const valves = channelsIn(zone.channels).flatMap((channel) => board?.[channel]?.valve ?? []);
  if (valves.length === 0) return null;
  const open = valves.filter((valve) => valve !== 'closed');
  if (open.length === 0) return { words: valves.length > 1 ? 'All closed' : 'Closed', open: false };
  // Open only for the minimum open pipe length (§10.6): the room itself asks for no heat.
  if (open.every((valve) => valve === 'kept_open') && open.length === valves.length) {
    return { words: 'Kept open, though the room asks for no heat', open: true };
  }
  if (open.length < valves.length) return { words: `${open.length} of ${valves.length} open`, open: true };
  return { words: valves.length > 1 ? 'All open' : 'Open', open: true };
}

/** The channels of a coordinator whose actuators are as the house's setting says. */
export interface Followers {
  board: string;
  /** "The root coordinator". */
  name: string;
  /** How many channels. */
  count: number;
  /** "Living room, channels 1 and 2", a room each. */
  rooms: string[];
}

/** Every channel in use whose actuators are as the house's setting says, by coordinator: what changing it turns. */
export function followers(house: House): Followers[] {
  const boards = new Map<string, Followers>();
  const add = (board: string, zone: number, channels: readonly number[]) => {
    if (channels.length === 0) return;
    // A name stands as it is written.
    const name = house.devices.get(board)?.name ?? capital(boardWords(house, board));
    const of = boards.get(board) ?? { board, name, count: 0, rooms: [] };
    of.count += channels.length;
    of.rooms.push(`${roomName(house, zone)}, ${channelWords(channels)}`);
    boards.set(board, of);
  };
  for (const zone of zonesInOrder(house.zones)) {
    add(zone.board, zone.zone, channelsIn((zone.channels & ~(zone.nc | zone.no)) >>> 0));
  }
  // Of a zone the feed tells nothing of, only its board does.
  for (const { path, channels } of house.devices.values()) {
    const untold = new Map<number, number[]>();
    for (const [channel, { zone, nc }] of (channels ?? []).entries()) {
      if (zone === null || house.zones.has(zone) || !house.actuators) continue;
      if (typeTold(nc, house.actuators) === 'house') untold.set(zone, [...(untold.get(zone) ?? []), channel]);
    }
    for (const [zone, its] of untold) add(path, zone, its);
  }
  // The root first, as in the tree.
  const place = ({ board }: Followers) => (board === 'root' ? '' : board);
  return [...boards.values()].sort((a, b) => place(a).localeCompare(place(b), 'en', { numeric: true }));
}

/** What the loops of `zone` on the coordinator at `path` depend on besides it: the lines to the coordinator whose port
 * its room unit is on. `null` where the unit is on the same one, or there is none. */
export function reliesOn(house: House, zone: Zone, path: string): string | null {
  const regulator = zone.unit === null ? null : parent(zone.unit);
  return regulator === null || regulator === path ? null : `Regulated by ${boardWords(house, regulator)}`;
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
    return [`${zoneName(zone)} leaves ${boardWords(house, zone.board)}: it no longer has ${were} there.`];
  });
}

/** What a channel of a zone's has: which way its actuators work, and how long its loop is, m, 0 for unknown. */
interface Loop {
  type: ChannelType;
  length: number;
}

/** The channels of `form` that serve `zone`. */
function wired(form: ManifoldForm, zone: number): Map<number, Loop> {
  return new Map(
    serving(form, zone).map((channel) => {
      const length = metres(form[lengthField(channel)] ?? '') ?? 0;
      return [channel, { type: form[typeField(channel)] ?? 'house', length }];
    }),
  );
}

function sameLoops(a: ReadonlyMap<number, Loop>, b: ReadonlyMap<number, Loop>): boolean {
  return (
    a.size === b.size &&
    [...a].every(([channel, { type, length }]) => {
      const loop = b.get(channel);
      return loop?.type === type && loop.length === length;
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
  if (!before) return null;
  const form = merged(before, change);
  const changed = channelsOf(form).filter((channel) =>
    [roomField(channel), typeField(channel), lengthField(channel)].some((field) => field in change),
  );
  const rooms = new Set([form, before].flatMap((f) => changed.flatMap((channel) => f[roomField(channel)] ?? [])));

  // What each room has here as the messages come in: a channel on another coordinator is none.
  const now = new Map([...rooms].map((room) => [room, wired(before, room)]));
  const commands: Command[] = [];
  for (const room of rooms) {
    const gets = wired(form, room);
    if (sameLoops(now.get(room) ?? new Map<number, Loop>(), gets)) continue;
    const typed = (type: ChannelType) =>
      maskOf([...gets].flatMap(([channel, loop]) => (loop.type === type ? [channel] : [])));
    const settings: ZoneSettings = {
      type: 'zone_settings',
      zone: room,
      board: path,
      channels: maskOf(gets.keys()),
      channels_nc: typed('normally_closed'),
      channels_no: typed('normally_open'),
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
