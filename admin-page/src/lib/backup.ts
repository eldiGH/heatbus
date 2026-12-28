// A backup file: the house's configuration as the TOML that the `heatbus` tool's `backup` and `restore` write and read
// (its `backup.rs`), so that a file from either restores on both. This module turns the configuration into the file's
// text and back; reading it from the root and restoring it is `lib/restore.ts`. `tools/heatbus/tests/data/house.toml`
// is a file that the tests of both sides read and write word for word.
//
// Only what was set is in a file, so that everything else stays at the firmware's defaults. No password is. A file with
// anything unknown in it, or with nothing, is refused as none: restored, it would reset the house.
//
// The weeks that rooms share are in every file, those that the firmware brings too, and an empty list where there are
// none, so that one taken away stays away. A file without them is from before there were any (27.12.2026). A room
// that follows one has its shape, whatever the room's own week in the file says.

import { TomlError, parse } from 'smol-toml';

import { base64 } from './base64.ts';
import { GROUPS, type RoomGroup, nameError } from './layout.ts';
import { type PortMode, channelsIn } from './messages.ts';
import { certificate } from './mqtt.ts';
import { nameFault } from './name.ts';
import { SHARED_WEEKS, type SharedShape } from './shared.ts';
import { OFFSETS } from './unit.ts';
import { Fault, HOUSE, UNIT, type Values, ZONE, readAll, readMetres, showAll, showMetres } from './values.ts';
import { BLANK, type Week, sameWeek } from './week.ts';
import { readShape, readWeek, showShape, showWeek } from './weektext.ts';

/** Zones a house can have. */
export const ZONES = 48;

/** Where a zone's loops are. */
export interface Loops {
  /** Their coordinator's path, as the feed has it: `root`, `2-1`. */
  board: string;
  /** Its channels, bit c for channel c, and those normally closed or normally open whatever the house's are. */
  channels: number;
  nc: number;
  no: number;
  /** How long the loop on each of them is, m, by channel; none for one unknown. */
  lengths: ReadonlyMap<number, number>;
}

/** What was set of one zone. */
export interface ZoneConfig {
  number: number;
  /** Empty for none. */
  name: string;
  /** Its room unit's path as the feed has it, `null` for none; absent where that was not set. */
  unit?: string | null;
  loops?: Loops;
  week: Week;
  /** Its settings, under their names in `zone_settings`. */
  settings: Values;
}

/** What was set of the root's network. */
export interface NetworkConfig {
  /** Whether it was set to be the root; `null` where that was not set. */
  root: boolean | null;
  /** The texts are empty where not set. */
  wifi: string;
  ntp: string;
  mqtt: string;
  port: number | null;
  tls: boolean | null;
  check: boolean | null;
  commands: boolean | null;
  ca: Uint8Array;
  user: string;
  prefix: string;
  /** The origins that may frame this page. */
  frame: string;
}

/** A week that rooms share (`lib/shared.ts`). */
export interface SharedWeekConfig extends SharedShape {
  /** Its place on the root, from 0: in a file, its place in the list. */
  at: number;
  /** The numbers of the zones that follow it. */
  zones: readonly number[];
}

/** The house's configuration, what was set of it. */
export interface Config {
  /** The house's settings, under their names in `house_settings`. */
  house: Values;
  /** The root's ports that have a mode, by number from 1. */
  ports: ReadonlyMap<number, PortMode>;
  /** What the root is called; empty for no name. */
  name: string;
  /** The least length of loops the root's manifold keeps open, m; 0 for none. */
  minOpen: number;
  network: NetworkConfig;
  groups: readonly RoomGroup[];
  /** The weeks that rooms share, in the order of their places; `null` in a file from before there were any. */
  shared: readonly SharedWeekConfig[] | null;
  /** The coordinators below, by path as the feed has it, each with its least open length, m. */
  boards: ReadonlyMap<string, number>;
  /** What those of them with a name are called, by path. */
  names: ReadonlyMap<string, string>;
  /** The room units, by path, each with what it adds to its sensors' readings, under the names in `Offsets`: those that
   * are not 0. */
  units: ReadonlyMap<string, Values>;
  /** By number. */
  zones: readonly ZoneConfig[];
}

/** A network of which nothing was set. */
const NO_NETWORK: NetworkConfig = {
  root: null,
  wifi: '',
  ntp: '',
  mqtt: '',
  port: null,
  tls: null,
  check: null,
  commands: null,
  ca: new Uint8Array(),
  user: '',
  prefix: '',
  frame: '',
};

/** A zone of which nothing was set. */
export function noZone(number: number): ZoneConfig {
  return { number, name: '', week: BLANK, settings: {} };
}

/** A path as a file has it, `2,1`, from the feed's `2-1`. */
function showPath(path: string): string {
  return path.replaceAll('-', ',');
}

/** `text`, a file's path of `what`, as the feed has it; a `Fault` where it is none. */
function readPath(what: string, text: string): string {
  const hops = text.split(/[,./]/).map((hop) => hop.trim());
  const sound = hops.length <= 8 && hops.every((hop) => /^([1-9]|1[0-5])$/.test(hop));
  if (!sound) throw new Fault(`${what}: “${text}” is no path of ports, like 2,1.`);
  return hops.join('-');
}

/** A mask of channels as a list, `0,2`, or `none`. */
function showChannels(mask: number): string {
  const channels = channelsIn(mask);
  return channels.length === 0 ? 'none' : channels.join(',');
}

/** Loops' lengths by channel as a list, `0: 42.5 m, 2: 20.0 m`. */
function showLengths(lengths: ReadonlyMap<number, number>): string {
  const known = [...lengths].sort(([a], [b]) => a - b);
  return known.map(([channel, metres]) => `${channel}: ${showMetres(metres)}`).join(', ');
}

/** The lengths of `text`, as `showLengths` writes them, none for 0; a `Fault` for one of a channel not in `channels`. */
function readLengths(what: string, text: string, channels: number): ReadonlyMap<number, number> {
  const lengths = new Map<number, number>();
  if (text.trim() === 'none' || text.trim() === '') return lengths;
  for (const entry of text.split(',')) {
    const [, channel, metres] = /^\s*(\d{1,2})\s*:(.*)$/.exec(entry) ?? [];
    if (channel === undefined || metres === undefined) {
      throw new Fault(`${what}: “${text}” is no list of lengths, like 0: 42.5 m, 2: 20 m.`);
    }
    if (!channelsIn(channels).includes(Number(channel))) {
      throw new Fault(`${what}: channel ${channel} is none of the room’s.`);
    }
    const length = readMetres(what, metres);
    if (length > 0) lengths.set(Number(channel), length);
  }
  return lengths;
}

/** The mask of `text`, `0,2` or `none`; a `Fault` where it is none. */
function readChannels(what: string, text: string): number {
  if (text.trim() === 'none' || text.trim() === '') return 0;
  const channels = text.split(',').map((c) => c.trim());
  if (!channels.every((c) => /^\d{1,2}$/.test(c) && Number(c) < 32)) {
    throw new Fault(`${what}: “${text}” is no list of channels, like 0,2.`);
  }
  return [...new Set(channels.map(Number))].reduce((mask, c) => mask + 2 ** c, 0);
}

/** `text` as TOML has it: quoted so that nothing in it needs an escape where that is possible, as the tool does. */
function quoted(text: string): string {
  if (text.includes('\n')) return `"""\n${text.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"""`;
  if (/["\\]/.test(text) && !/['\p{Cc}]/u.test(text)) return `'${text}'`;
  // JSON's escapes are TOML's too; DEL it leaves as it is, which TOML does not.
  return JSON.stringify(text).replaceAll('\x7f', '\\u007F');
}

/** `der` as PEM. */
function pem(der: Uint8Array): string {
  const lines = base64(der).match(/.{1,64}/g) ?? [];
  return `-----BEGIN CERTIFICATE-----\n${lines.join('\n')}\n-----END CERTIFICATE-----\n`;
}

/** One table of a file: its head, then a line for each member that is there. */
function table(head: string, members: readonly (readonly [key: string, value: unknown])[]): string {
  const lines = members.flatMap(([key, value]) => {
    if (value === undefined || value === null || value === '') return [];
    if (typeof value === 'string') return [`${key} = ${quoted(value)}\n`];
    return [`${key} = ${Array.isArray(value) ? `[${value.join(', ')}]` : JSON.stringify(value)}\n`];
  });
  return (head === '' ? '' : `${head}\n`) + lines.join('');
}

/** `config` as a file's text, in the tool's own order. */
export function writeBackup(config: Config): string {
  const { house, ports, name, minOpen, network, groups, shared, boards, names, units, zones } = config;
  const tables: string[] = [];
  const own = table('', [
    ['name', name],
    ['min_open', minOpen === 0 ? null : showMetres(minOpen)],
    // None said to be there: those the firmware brings were taken away.
    ['shared_week', shared?.length === 0 ? shared : null],
  ]);
  if (own !== '') tables.push(own);
  const settings = showAll(HOUSE, house);
  if (settings.length > 0) tables.push(table('[house]', settings));
  // By their numbers' text, as the tool's map has them: 1, 10, 2.
  const modes = [...ports].map(([port, mode]) => [String(port), mode] as const);
  for (const [port, mode] of modes.sort(([a], [b]) => (a < b ? -1 : 1))) {
    tables.push(table(`[ports.${port}]`, [['mode', mode]]));
  }
  const wired = table('', [
    ['root', network.root],
    ['wifi', network.wifi],
    ['ntp', network.ntp],
    ['mqtt', network.mqtt],
    ['mqtt_port', network.port],
    ['mqtt_tls', network.tls],
    ['mqtt_tls_check', network.check],
    ['mqtt_commands', network.commands],
    ['mqtt_ca', network.ca.length === 0 ? '' : pem(network.ca)],
    ['mqtt_user', network.user],
    ['mqtt_prefix', network.prefix],
    ['admin_frame', network.frame],
  ]);
  if (wired !== '') tables.push(`[network]\n${wired}`);
  for (const { name, zones } of groups) {
    tables.push(
      table('[[group]]', [
        ['name', name],
        ['zones', zones.length === 0 ? null : zones],
      ]),
    );
  }
  for (const { name, cells, zones } of shared ?? []) {
    tables.push(
      table('[[shared_week]]', [
        ['name', name],
        ['week', showShape({ cells })],
        ['zones', zones.length === 0 ? null : zones],
      ]),
    );
  }
  for (const [path, metres] of boards) {
    tables.push(
      table('[[board]]', [
        ['path', showPath(path)],
        ['name', names.get(path)],
        ['min_open', showMetres(metres)],
      ]),
    );
  }
  for (const [path, offsets] of units) {
    tables.push(table('[[unit]]', [['path', showPath(path)], ...showAll(UNIT, offsets)]));
  }
  for (const zone of zones) {
    tables.push(
      table('[[zone]]', [
        ['number', zone.number],
        ['name', zone.name],
        ['unit', zone.unit === null ? 'none' : zone.unit === undefined ? null : showPath(zone.unit)],
        ['week', showWeek(zone.week)],
        ...showAll(ZONE, zone.settings),
      ]),
    );
    if (zone.loops) {
      const { board, channels, nc, no, lengths } = zone.loops;
      tables.push(
        table('[zone.actuators]', [
          ['board', board === 'root' ? 'here' : showPath(board)],
          ['channels', showChannels(channels)],
          ['nc', nc === 0 ? null : showChannels(nc)],
          ['no', no === 0 ? null : showChannels(no)],
          ['lengths', lengths.size === 0 ? null : showLengths(lengths)],
        ]),
      );
    }
  }
  return tables.join('\n');
}

/** A table of a file being read, each member taken once: what is left at the end is not known. */
class Table {
  readonly #what: string;
  readonly #left: Map<string, unknown>;

  /** `value`, which has to be a table, called `what`. */
  constructor(what: string, value: unknown) {
    if (typeof value !== 'object' || value === null || Array.isArray(value) || value instanceof Date) {
      throw new Fault(`${what} has to be a table.`);
    }
    this.#what = what;
    this.#left = new Map(Object.entries(value));
  }

  /** Member `key`, `undefined` where there is none. */
  take(key: string): unknown {
    const value = this.#left.get(key);
    this.#left.delete(key);
    return value;
  }

  /** The place of member `key`, for a reader. */
  place(key: string): string {
    return this.#what === '' ? key : `${this.#what}: ${key}`;
  }

  text(key: string): string | undefined {
    const value = this.take(key);
    if (value === undefined || typeof value === 'string') return value;
    throw new Fault(`${this.place(key)} has to be a text in quotes.`);
  }

  /** A text of `bytes` at most, empty where there is none. */
  short(key: string, bytes: number): string {
    const text = this.text(key) ?? '';
    if (new TextEncoder().encode(text).length <= bytes && !text.includes('\0')) return text;
    throw new Fault(`${this.place(key)} is too long: at most ${bytes} bytes.`);
  }

  /** A whole number from 0 to `max`. */
  number(key: string, max: number): number | undefined {
    const value = this.take(key);
    if (value === undefined) return undefined;
    if (typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= max) return value;
    throw new Fault(`${this.place(key)} has to be a number from 0 to ${max}.`);
  }

  flag(key: string): boolean | null {
    const value = this.take(key);
    if (value === undefined) return null;
    if (typeof value === 'boolean') return value;
    throw new Fault(`${this.place(key)} has to be true or false.`);
  }

  /** Whether there is a member `key`. */
  has(key: string): boolean {
    return this.#left.has(key);
  }

  /** The tables of the array `key`, each called by `what`. */
  tables(key: string, what: (i: number) => string): Table[] {
    const value = this.take(key) ?? [];
    if (!Array.isArray(value)) throw new Fault(`[[${key}]] has to be written with two brackets.`);
    return value.map((item: unknown, i) => new Table(what(i), item));
  }

  /** Every member. */
  entries(): [key: string, value: unknown][] {
    return [...this.#left];
  }

  /** Every member left, each a text. */
  texts(): Map<string, string> {
    return new Map([...this.#left.keys()].map((key) => [key, this.text(key) ?? '']));
  }

  /** Nothing may be left. */
  end(): void {
    const [key] = this.#left.keys();
    if (key !== undefined) throw new Fault(`${this.place(key)} is nothing a backup has.`);
  }
}

/** What a port can be. */
const MODES: readonly PortMode[] = ['unconfigured', 'room_unit', 'uplink_slave', 'uplink_master', 'actuator_out'];

/** The ports' modes in a file's `ports`. */
function readPorts(value: unknown): Map<number, PortMode> {
  const ports = new Map<number, PortMode>();
  for (const [number, port] of value === undefined ? [] : new Table('[ports]', value).entries()) {
    const what = `[ports.${number}]`;
    if (!/^([1-9]|1[0-5])$/.test(number)) throw new Fault(`${what}: the ports are 1 to 15.`);
    const members = new Table(what, port);
    const mode = members.text('mode');
    members.end();
    if (mode === undefined) continue;
    const known = MODES.find((name) => name === mode.trim());
    if (known === undefined) throw new Fault(`${what}: “${mode}” is none of ${MODES.join(', ')}.`);
    ports.set(Number(number), known);
  }
  return ports;
}

function readNetwork(value: unknown): NetworkConfig {
  if (value === undefined) return NO_NETWORK;
  const t = new Table('[network]', value);
  const ca = t.text('mqtt_ca') ?? '';
  const read = ca === '' ? { der: NO_NETWORK.ca } : certificate(new TextEncoder().encode(ca));
  if ('error' in read) throw new Fault(`${t.place('mqtt_ca')}: ${read.error}`);
  // 0 is MQTT's own port, as in the register: the same as none set.
  const port = t.number('mqtt_port', 65_534) ?? null;
  const network = {
    root: t.flag('root'),
    wifi: t.short('wifi', 32),
    ntp: t.short('ntp', 64),
    mqtt: t.short('mqtt', 64),
    port: port === 0 ? null : port,
    tls: t.flag('mqtt_tls'),
    check: t.flag('mqtt_tls_check'),
    commands: t.flag('mqtt_commands'),
    ca: read.der,
    user: t.short('mqtt_user', 64),
    prefix: t.short('mqtt_prefix', 32),
    frame: t.short('admin_frame', 128),
  };
  t.end();
  return network;
}

/** The zones of `t`'s list, none of which is in `seen`, where they are put: `twice` says what one there is. */
function readZoneList(t: Table, seen: Set<number>, twice: string): number[] {
  const zones = t.take('zones') ?? [];
  if (!Array.isArray(zones)) throw new Fault(`${t.place('zones')} has to be a list, like [0, 3].`);
  return zones.map((zone: unknown) => {
    if (typeof zone !== 'number' || !Number.isInteger(zone) || zone < 0 || zone >= ZONES) {
      throw new Fault(`${t.place('zones')} has to be numbers from 0 to ${ZONES - 1}.`);
    }
    if (seen.has(zone)) throw new Fault(`${t.place('zones')}: zone ${zone} ${twice}.`);
    seen.add(zone);
    return zone;
  });
}

function readShared(tables: readonly Table[]): SharedWeekConfig[] {
  if (tables.length > SHARED_WEEKS) {
    throw new Fault(`There are ${tables.length} weeks that rooms share: at most ${SHARED_WEEKS}.`);
  }
  const seen = new Set<number>();
  return tables.map((t, at) => {
    const name = readName(t.place('name'), t.text('name'));
    if (name === '') throw new Fault(`${t.place('name')}: A week that rooms share needs a name.`);
    const { cells } = readShape(t.place('week'), t.text('week') ?? '');
    const zones = readZoneList(t, seen, 'follows another already');
    t.end();
    return { at, name, cells, zones: zones.sort((a, b) => a - b) };
  });
}

function readGroups(tables: readonly Table[]): RoomGroup[] {
  if (tables.length > GROUPS) throw new Fault(`There are ${tables.length} groups: at most ${GROUPS}.`);
  const seen = new Set<number>();
  return tables.map((t) => {
    const name = (t.text('name') ?? '').trim();
    const fault = nameError(name);
    if (fault !== null) throw new Fault(`${t.place('name')}: ${fault}`);
    const zones = readZoneList(t, seen, 'is in a group already');
    t.end();
    return { name, zones };
  });
}

/** A coordinator's name in a file, trimmed; empty for none. */
function readName(what: string, text: string | undefined): string {
  const fault = nameFault(text ?? '');
  if (fault !== null) throw new Fault(`${what}: ${fault}`);
  return (text ?? '').trim();
}

function readBoards(tables: readonly Table[]): { boards: Map<string, number>; names: Map<string, string> } {
  const boards = new Map<string, number>();
  const names = new Map<string, string>();
  for (const t of tables) {
    const path = readPath(t.place('path'), t.text('path') ?? '');
    const name = readName(t.place('name'), t.text('name'));
    const metres = readMetres(t.place('min_open'), t.text('min_open') ?? '');
    t.end();
    if (boards.has(path)) throw new Fault(`${t.place('path')}: this coordinator is in the file twice.`);
    boards.set(path, metres);
    if (name !== '') names.set(path, name);
  }
  return { boards, names };
}

/** Those of a room unit's `offsets` that are further from 0 than it takes. */
export function beyondLimits(offsets: Values): (typeof UNIT)[number][] {
  return UNIT.filter(({ member }) => {
    const { limit, scale } = OFFSETS[member];
    return Math.abs(Number(offsets[member] ?? 0)) > limit * scale;
  });
}

function readUnits(tables: readonly Table[], boards: ReadonlyMap<string, number>): Map<string, Values> {
  const units = new Map<string, Values>();
  for (const t of tables) {
    const path = readPath(t.place('path'), t.text('path') ?? '');
    if (units.has(path)) throw new Fault(`${t.place('path')}: this room unit is in the file twice.`);
    if (boards.has(path)) throw new Fault(`${t.place('path')}: this is a coordinator in the file too.`);
    const offsets = readAll(UNIT, `The room unit ${showPath(path)}`, t.texts());
    const [beyond] = beyondLimits(offsets);
    if (beyond !== undefined) {
      const { key, member, shape } = beyond;
      const most = `${OFFSETS[member].limit} ${shape.slice(1)}`;
      throw new Fault(`The room unit ${showPath(path)}: ${key}: at most ${most} either way.`);
    }
    units.set(path, Object.fromEntries(Object.entries(offsets).filter(([, value]) => value !== 0)));
  }
  return units;
}

function readLoops(what: string, value: unknown): Loops {
  const t = new Table(what, value);
  const board = t.text('board') ?? '';
  const channels = readChannels(t.place('channels'), t.text('channels') ?? '');
  const loops = {
    board: board.trim() === 'here' ? 'root' : readPath(t.place('board'), board),
    channels,
    nc: readChannels(t.place('nc'), t.text('nc') ?? ''),
    no: readChannels(t.place('no'), t.text('no') ?? ''),
    lengths: readLengths(t.place('lengths'), t.text('lengths') ?? '', channels),
  };
  t.end();
  if ((loops.nc & loops.no) !== 0) throw new Fault(`${what}: a channel is normally closed or normally open, not both.`);
  return loops;
}

/** What `zone` shares with one of `others`: the root would take it from one of the two. A `Fault` where it does. */
function notShared(zone: ZoneConfig, others: Iterable<ZoneConfig>): void {
  const { number, unit, loops } = zone;
  for (const other of others) {
    if (typeof unit === 'string' && other.unit === unit) {
      throw new Fault(`Zone ${number}: unit: zone ${other.number} has this room unit already.`);
    }
    if (loops === undefined || other.loops?.board !== loops.board) continue;
    const theirs = new Set(channelsIn(other.loops.channels));
    const twice = channelsIn(loops.channels).find((c) => theirs.has(c));
    if (twice !== undefined) {
      throw new Fault(`Zone ${number}: actuators: zone ${other.number} has channel ${twice} already.`);
    }
  }
}

function readZones(tables: readonly Table[]): ZoneConfig[] {
  const zones = new Map<number, ZoneConfig>();
  for (const t of tables) {
    const number = t.number('number', ZONES - 1);
    if (number === undefined) throw new Fault(`${t.place('number')} is missing.`);
    const what = `Zone ${number}`;
    if (zones.has(number)) throw new Fault(`${what} is in the file twice.`);
    const name = (t.text('name') ?? '').trim();
    const fault = nameFault(name);
    if (fault !== null) throw new Fault(`${what}: name: ${fault}`);
    const unit = t.text('unit');
    const loops = t.take('actuators');
    // A backup from before 27.12.2026 names a room's mode. One in Manual kept its normal temperature whatever its
    // week, which is now a week of Normal alone; its levels keep their temperatures.
    const mode = t.text('mode')?.trim();
    if (mode !== undefined && mode !== 'auto' && mode !== 'manual') {
      throw new Fault(`${what}: mode: “${mode}” is neither auto nor manual, and a room has no mode now.`);
    }
    // One from before then may say whether ∞ was offered at the wall, which it is wherever a change stays now.
    t.text('forever');
    const week = readWeek(what, t.text('week') ?? '');
    const zone: ZoneConfig = {
      number,
      name,
      ...(unit === undefined ? {} : { unit: unit.trim() === 'none' ? null : readPath(`${what}: unit`, unit) }),
      ...(loops === undefined ? {} : { loops: readLoops(`${what}: actuators`, loops) }),
      week: mode === 'manual' ? { ...week, cells: BLANK.cells } : week,
      // Every other member is a setting.
      settings: readAll(ZONE, what, t.texts()),
    };
    notShared(zone, zones.values());
    zones.set(number, zone);
  }
  return [...zones.values()].sort((a, b) => a.number - b.number);
}

/** Whether nothing is set in `config`. */
function isEmpty(config: Config): boolean {
  return writeBackup(config) === '';
}

/** The configuration in a file's `text`, or what is wrong with it. */
export function readBackup(text: string): { config: Config } | { error: string } {
  try {
    const t = new Table('', parse(text));
    const name = readName('name', t.text('name'));
    const minOpen = t.text('min_open');
    const house = t.take('house');
    const below = readBoards(t.tables('board', (i) => `Board ${i + 1}`));
    const config: Config = {
      house: house === undefined ? {} : readAll(HOUSE, '[house]', new Table('[house]', house).texts()),
      ports: readPorts(t.take('ports')),
      name,
      minOpen: minOpen === undefined ? 0 : readMetres('min_open', minOpen),
      network: readNetwork(t.take('network')),
      groups: readGroups(t.tables('group', (i) => `Group ${i + 1}`)),
      shared: t.has('shared_week') ? readShared(t.tables('shared_week', (i) => `Shared week ${i + 1}`)) : null,
      ...below,
      units: readUnits(
        t.tables('unit', (i) => `Unit ${i + 1}`),
        below.boards,
      ),
      zones: readZones(t.tables('zone', (i) => `The file’s zone ${i + 1}`)),
    };
    t.end();
    return isEmpty(config) ? { error: 'Nothing is set in this file.' } : { config };
  } catch (error) {
    if (error instanceof Fault) return { error: error.message };
    if (error instanceof TomlError) return { error: `This is no backup: line ${error.line} cannot be read.` };
    throw error;
  }
}

/** Whether `a` and `b` say the same of a zone. */
export function sameZone(a: ZoneConfig, b: ZoneConfig): boolean {
  const plain = ({ number, name, unit, loops, settings }: ZoneConfig) =>
    JSON.stringify([
      number,
      name,
      unit === null ? 'none' : unit,
      loops && [loops.board, loops.channels, loops.nc, loops.no, showLengths(loops.lengths)],
      showAll(ZONE, settings),
    ]);
  return plain(a) === plain(b) && sameWeek(a.week, b.week);
}
