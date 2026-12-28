// A backup taken from the root and a backup file restored to it (docs/notes/admin-page.md, "Backups as built"; the
// file is `lib/backup.ts`). The root tells what was set of it in a few asks (`read_house`, `read_zone`, …), and a
// restore goes back through the messages that the settings' own forms send, each value there or `default`.
//
// Before anything is changed the whole file is checked: here for what it is, and by the root, which is asked of every
// message whether it would take it (`dry`). What the house holds already is not sent.
//
// What a restore leaves: the passwords, which are in no file; the Wi-Fi and whether this is the root, since a page
// that changed those would cut itself off; and coordinators and room units below that the file does not name. One it
// names that does not answer is said, and nothing else waits for it.
//
// Plain TypeScript with its effects passed in, and a Svelte store: `$backups` is its `State`.

import { base64 } from './base64.ts';
import {
  type Config,
  type Loops,
  type NetworkConfig,
  type SharedWeekConfig,
  ZONES,
  type ZoneConfig,
  beyondLimits,
  noZone,
  readBackup,
  sameZone,
  writeBackup,
} from './backup.ts';
import { type BoardSettings, boardName } from './board.ts';
import { type Command, type Outcome, outcomeWords } from './control.ts';
import { encodeLayout } from './layout.ts';
import { channelsIn, lengthsOf } from './messages.ts';
import type { MqttSettings } from './mqtt.ts';
import { nameBytes } from './name.ts';
import {
  SHARED_WEEKS,
  changedLevels,
  followCommand,
  noSharedWeek,
  sameShape,
  shapeOf,
  sharedWeekCommand,
} from './shared.ts';
import type { House } from './tree.ts';
import { unitSettings } from './unit.ts';
import { HOUSE, type Setting, UNIT, type Value, type Values, ZONE, show } from './values.ts';
import { BLANK, sameWeek, weekCommand, weekOf } from './week.ts';

/** What a backup asks: reads of what was set, and what the settings' own forms never send. */
export type BackupCommand =
  | { type: 'read_house' | 'read_network' | 'read_mqtt' }
  /** The first zone from this one on that has anything set. */
  | { type: 'read_zone'; zone: number }
  /** The broker's root certificate from this byte on. */
  | { type: 'read_ca'; place: number }
  /** Who may frame this page, in base64. */
  | { type: 'admin_frame'; frame: string };

/** One message of a restore. */
export interface Step {
  /** What it sets, for a reader: "Living room". */
  what: string;
  command: Command;
  /** The coordinator or room unit below that it goes to; one that does not answer ends no restore. */
  board?: string;
}

/** What the root could not be asked or did not take, in words for the page. */
class Failed extends Error {}

/** How often an ask is sent that gets no answer: all of them can be sent again. */
const TRIES = 4;
/** The same of one that comes to a busy root: it has room for only so many settings on their way to the devices below,
 * and each is there in some seconds. */
const BUSY_TRIES = 30;
/** How long to wait before that, ms. */
export const AGAIN_MS = 1000;

/** What the backups do in the world. */
export interface Effects {
  /** Ask the root for a command, or whether it would take it. */
  ask(command: Command, dry?: boolean): Promise<Outcome>;
  /** The house as the feed tells it now. */
  house(): House;
  /** Have the browser keep `text` as the file `name`. */
  save(name: string, text: string): void;
  /** Run `f` in `ms`. */
  after(ms: number, f: () => void): void;
  /** The time now. */
  now(): Date;
}

/** What a restore of a file would do, for a reader. */
export interface Preview {
  /** The file's name. */
  file: string;
  /** The names of the rooms in it. */
  rooms: readonly string[];
  /** The rooms that hold something now and are not in it: cleared. */
  cleared: readonly string[];
  /** What else to know before. */
  notes: readonly string[];
  /** How many settings, rooms and so on it changes. */
  changes: number;
}

/** Where the backups stand. */
export type State =
  | { kind: 'idle' }
  /** The house is read, for a file or for a preview. */
  | { kind: 'reading'; why: 'save' | 'check' }
  | { kind: 'saved'; file: string; notes: readonly string[] }
  /** A file was read and checked: it waits to be restored. */
  | { kind: 'chosen'; preview: Preview }
  /** Being restored: `done` of `all` messages taken. */
  | { kind: 'restoring'; done: number; all: number }
  | { kind: 'restored'; notes: readonly string[] }
  | { kind: 'failed'; reason: string };

/** A zone's name for a reader. */
function called({ name, number }: ZoneConfig): string {
  return name === '' ? `Zone ${number + 1}` : name;
}

/** The coordinator at `path`, for a reader: by its name among `names`, else by where it is. */
function coordinator(path: string, names: ReadonlyMap<string, string>): string {
  return names.get(path) ?? `The coordinator on port ${path.replaceAll('-', ', then port ')}`;
}

/** The room unit at `path`, for a reader: by its room among `zones`, else by where it is. */
function roomUnit(path: string, zones: readonly ZoneConfig[]): string {
  const zone = zones.find(({ unit }) => unit === path);
  return zone === undefined
    ? `The room unit on port ${path.replaceAll('-', ', then port ')}`
    : `The room unit of ${called(zone)}`;
}

/** An object's members, none where it is not one. */
function members(value: unknown): Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function numberOf(value: unknown): number | null {
  return typeof value === 'number' ? value : null;
}

function flag(value: unknown): boolean | null {
  return typeof value === 'boolean' ? value : null;
}

/** Those of `settings` that the root's `set` has. */
function valuesOf(settings: readonly Setting[], set: Readonly<Record<string, unknown>>): Values {
  const values: Record<string, Value> = {};
  for (const { member } of settings) {
    const value = set[member];
    if (typeof value === 'number' || typeof value === 'string') values[member] = value;
  }
  return values;
}

/** The zone a `read_zone` told, its week still to be read; `null` where there is none further. */
function zoneOf(told: Readonly<Record<string, unknown>>): ZoneConfig | null {
  const number = numberOf(told.zone);
  if (number === null) return null;
  const set = members(told.set);
  const { unit, board } = set;
  const channels = numberOf(set.channels) ?? 0;
  const lengths = lengthsOf(channels, set.lengths) ?? new Map<number, number>();
  const loops: Loops | null =
    typeof board === 'string'
      ? { board, channels, nc: numberOf(set.channels_nc) ?? 0, no: numberOf(set.channels_no) ?? 0, lengths }
      : null;
  return {
    number,
    name: text(told.name),
    ...(unit === null || typeof unit === 'string' ? { unit } : {}),
    ...(loops === null ? {} : { loops }),
    week: BLANK,
    settings: valuesOf(ZONE, set),
  };
}

/** Every one of `settings`: its value in `values`, or `default`, which takes it back to that. */
function whole(settings: readonly Setting[], values: Values): Record<string, Value> {
  return Object.fromEntries(settings.map(({ member }) => [member, values[member] ?? 'default']));
}

/** The message that makes a zone what `zone` says, all but its week. */
function zoneCommand({ number, name, unit, loops, settings }: ZoneConfig): Command {
  // The forms' own type has no `default`: only a restore sends one.
  const command: Record<string, Value | null> & { type: 'zone_settings'; zone: number } = {
    type: 'zone_settings',
    zone: number,
    name: base64(nameBytes(name)),
    ...whole(ZONE, settings),
    unit: unit === undefined ? 'default' : unit,
    ...(loops
      ? {
          board: loops.board,
          channels: loops.channels,
          channels_nc: loops.nc,
          channels_no: loops.no,
          lengths: channelsIn(loops.channels)
            .map((channel) => loops.lengths.get(channel) ?? 0)
            .join(' '),
        }
      : { board: 'default' }),
  };
  return command;
}

/** What makes the network `held` the file's, `wanted`: all but the root's part in the tree and its Wi-Fi. */
function networkSteps(held: NetworkConfig, wanted: NetworkConfig): Step[] {
  const steps: Step[] = [];
  if (held.ntp !== wanted.ntp) {
    steps.push({ what: 'the time server', command: { type: 'ntp', server: base64(wanted.ntp) } });
  }
  const mqtt: MqttSettings = {
    type: 'mqtt_settings',
    ...(held.mqtt === wanted.mqtt ? {} : { host: base64(wanted.mqtt) }),
    ...(held.port === wanted.port ? {} : { port: wanted.port }),
    ...(held.tls === wanted.tls ? {} : { tls: wanted.tls }),
    ...(held.check === wanted.check ? {} : { check: wanted.check }),
    ...(held.commands === wanted.commands ? {} : { commands: wanted.commands }),
    ...(held.user === wanted.user ? {} : { user: base64(wanted.user) }),
    ...(held.prefix === wanted.prefix ? {} : { prefix: base64(wanted.prefix) }),
  };
  const ca = base64(wanted.ca);
  // The certificate first: the broker's other settings may need it.
  if (base64(held.ca) !== ca) steps.push({ what: 'the broker’s root certificate', command: { type: 'mqtt_ca', ca } });
  if (Object.keys(mqtt).length > 1) steps.push({ what: 'the MQTT broker', command: mqtt });
  if (held.frame !== wanted.frame) {
    const command: Command = { type: 'admin_frame', frame: base64(wanted.frame) };
    steps.push({ what: 'who may show this page in a frame (admin_frame)', command });
  }
  return steps;
}

/**
 * The weeks that rooms share as they are to stand once `wanted` is restored over `held`: in the places they have,
 * where the root holds the same ones in the same order. A file from before them changes none, and no room follows one.
 */
function sharedOf(held: Config, wanted: Config): readonly SharedWeekConfig[] {
  const has = held.shared ?? [];
  if (wanted.shared === null) return has.map((week) => ({ ...week, zones: [] }));
  const same =
    has.length === wanted.shared.length && wanted.shared.every((week, i) => has[i] && sameShape(week, has[i]));
  return same ? wanted.shared.map((week, i) => ({ ...week, at: has[i]?.at ?? i })) : wanted.shared;
}

/** The place of the one of `shared` that zone `number` follows; `null` for none. */
function placeOf(shared: readonly SharedWeekConfig[], number: number): number | null {
  return shared.find(({ zones }) => zones.includes(number))?.at ?? null;
}

/** The messages that make the house `held` the file's, `wanted`. */
export function stepsTo(held: Config, wanted: Config): Step[] {
  const steps: Step[] = [];
  if (HOUSE.some(({ member }) => held.house[member] !== wanted.house[member])) {
    const command = { type: 'house_settings', ...whole(HOUSE, wanted.house) } as Command;
    steps.push({ what: 'the house’s settings', command });
  }
  steps.push(...networkSteps(held.network, wanted.network));
  const [had, shared] = [held.shared ?? [], sharedOf(held, wanted)];
  const zoneIn = (config: Config, number: number) =>
    config.zones.find((zone) => zone.number === number) ?? noZone(number);
  const numbers = Array.from({ length: ZONES }, (_, number) => number);
  // The rooms that are to follow none or another let go first: a shared week that changes changes theirs no more.
  for (const number of numbers) {
    const before = placeOf(had, number);
    if (before === null || before === placeOf(shared, number)) continue;
    steps.push({ what: `${called(zoneIn(held, number))}’s week`, command: followCommand(number, null) });
  }
  for (let at = 0; at < SHARED_WEEKS; at += 1) {
    const [before, after] = [had, shared].map((weeks) => weeks.find((week) => week.at === at));
    if (after === undefined ? before === undefined : before !== undefined && sameShape(before, after)) continue;
    const command = after === undefined ? noSharedWeek(at) : sharedWeekCommand(at, after);
    steps.push({ what: `the shared week “${(after ?? before)?.name ?? ''}”`, command });
  }
  for (let number = 0; number < ZONES; number += 1) {
    const [was, has] = [zoneIn(held, number), zoneIn(wanted, number)];
    const what = called(has.name === '' ? was : has);
    if (!sameZone({ ...was, week: BLANK }, { ...has, week: BLANK })) steps.push({ what, command: zoneCommand(has) });
    const at = placeOf(shared, number);
    if (at === null) {
      if (!sameWeek(was.week, has.week)) {
        steps.push({ what: `${what}’s week`, command: weekCommand(number, has.week) });
      }
    } else if (placeOf(had, number) !== at || changedLevels(was.week, has.week).size > 0) {
      // Every level, whatever the room had: its shape is the shared one's.
      const levels = new Map(has.week.levels.map((value, i) => [i + 1, value]));
      steps.push({ what: `${what}’s week`, command: followCommand(number, at, levels) });
    }
  }
  const layout = encodeLayout(wanted.groups);
  if (encodeLayout(held.groups) !== layout) steps.push({ what: 'the groups', command: { type: 'layout', layout } });
  const own: BoardSettings = { type: 'board_settings', path: 'root' };
  // A port the file does not name keeps its mode: one may be the way to this page's own coordinators.
  for (const [port, mode] of wanted.ports) if (held.ports.get(port) !== mode) own[`port_${port}`] = mode;
  if (held.minOpen !== wanted.minOpen) own.min_open = wanted.minOpen === 0 ? 'default' : wanted.minOpen;
  if (held.name !== wanted.name) own.name = boardName('root', wanted.name).name;
  if (Object.keys(own).length > 2) {
    steps.push({ what: 'the root’s name, ports and least open length', command: own });
  }
  for (const [path, metres] of wanted.boards) {
    const what = coordinator(path, wanted.names);
    // One the file lists without a name has none. The root keeps a name for the place, so it is set whether the
    // coordinator there answers or not, in a message of its own.
    const name = wanted.names.get(path) ?? '';
    if ((held.names.get(path) ?? '') !== name) {
      steps.push({ what: `${what}’s name`, command: boardName(path, name) });
    }
    if (held.boards.get(path) !== metres) {
      steps.push({ what, command: { type: 'board_settings', path, min_open: metres }, board: path });
    }
  }
  for (const [path, offsets] of wanted.units) {
    const has = held.units.get(path);
    // All of them where the root does not know the unit's.
    const other = UNIT.filter(({ member }) => has === undefined || (has[member] ?? 0) !== (offsets[member] ?? 0));
    if (other.length === 0) continue;
    const change = Object.fromEntries(other.map(({ member }) => [member, Number(offsets[member] ?? 0)]));
    steps.push({ what: roomUnit(path, wanted.zones), command: unitSettings(path, change), board: path });
  }
  return steps;
}

/** What a reader should know before `wanted` is restored over `held`. */
function notesOn(held: Config, wanted: Config): string[] {
  const notes: string[] = [];
  const { root, wifi } = wanted.network;
  if (root !== true) notes.push('This file is not from a root, but from another coordinator.');
  if (wifi !== '' && wifi !== held.network.wifi) {
    notes.push(`The file’s Wi-Fi is “${wifi}”. The root stays on its own: change it under Network.`);
  }
  if (wanted.network.mqtt !== '' && wanted.network.mqtt !== held.network.mqtt) {
    notes.push('The file’s MQTT broker is another: check its password under MQTT afterwards.');
  }
  if (wanted.shared === null && held.shared?.some(({ zones }) => zones.length > 0)) {
    notes.push('The file is from before rooms could share a week: each room gets its week there as its own.');
  }
  return notes;
}

/** A device below that did not take what is its own by `file`, for a reader. */
function missed(path: string, file: Config): string {
  const again = 'Restore the file again once it does.';
  return file.boards.has(path)
    ? `${coordinator(path, file.names)} does not answer: its least open length is not restored. ${again}`
    : `${roomUnit(path, file.zones)} does not answer: its sensors’ calibration is not restored. ${again}`;
}

/** The date and time as the file and its name have them. */
function stamp(now: Date): { date: string; time: string } {
  const two = (n: number) => String(n).padStart(2, '0');
  return {
    date: `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`,
    time: `${two(now.getHours())}:${two(now.getMinutes())}`,
  };
}

/** The largest file read: a backup of a full house is some 60 KB. */
const MAX_FILE = 512 * 1024;

/** The page's backups: kept above the views, so that looking at a room meanwhile breaks nothing off. */
export class Backups {
  readonly #effects: Effects;
  #state: State = { kind: 'idle' };
  /** The file chosen. */
  #wanted: Config | null = null;
  readonly #listeners = new Set<(state: State) => void>();

  constructor(effects: Effects) {
    this.#effects = effects;
  }

  /** The current state. */
  get state(): State {
    return this.#state;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: State) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** Read the house and have the browser keep it as a file. */
  async save(): Promise<void> {
    if (this.#busy()) return;
    this.#set({ kind: 'reading', why: 'save' });
    await this.#guarded(async () => {
      const { config, notes } = await this.#take();
      const { date, time } = stamp(this.#effects.now());
      const file = `heatbus-${date}.toml`;
      this.#effects.save(file, `# heatbus configuration, ${date} ${time}\n${writeBackup(config)}`);
      this.#set({ kind: 'saved', file, notes });
    });
  }

  /** Read and check `file`, and say what restoring it would do; nothing is changed. */
  async choose(name: string, file: Blob): Promise<void> {
    if (this.#busy()) return;
    this.#wanted = null;
    this.#set({ kind: 'reading', why: 'check' });
    await this.#guarded(async () => {
      const wanted = await this.#read(file);
      const { config: held } = await this.#take();
      const steps = stepsTo(held, wanted);
      const away = await this.#checked(steps);
      const inFile = new Set(wanted.zones.map((zone) => zone.number));
      this.#wanted = wanted;
      this.#set({
        kind: 'chosen',
        preview: {
          file: name,
          rooms: wanted.zones.map(called),
          cleared: held.zones.filter((zone) => !inFile.has(zone.number)).map(called),
          notes: [...notesOn(held, wanted), ...[...away].map((path) => missed(path, wanted))],
          changes: steps.length - away.size,
        },
      });
    });
  }

  /** Put the file away, or what the last one came to. */
  cancel(): void {
    if (this.#busy()) return;
    this.#wanted = null;
    this.#set({ kind: 'idle' });
  }

  /** Make the house what the file chosen says. */
  async restore(): Promise<void> {
    const wanted = this.#wanted;
    if (this.#busy() || wanted === null) return;
    this.#wanted = null;
    this.#set({ kind: 'reading', why: 'check' });
    await this.#guarded(async () => {
      // Read and checked again: the house may have changed since the file was chosen.
      const { config: held } = await this.#take();
      const steps = stepsTo(held, wanted);
      const away = await this.#checked(steps);
      const sent = steps.filter((step) => step.board === undefined || !away.has(step.board));
      for (const [done, step] of sent.entries()) {
        this.#set({ kind: 'restoring', done, all: sent.length });
        const outcome = await this.#asked(step.command);
        if (outcome.kind === 'done') continue;
        if (step.board !== undefined && outcome.kind === 'refused') {
          away.add(step.board);
          continue;
        }
        const began = done === 0 ? 'Nothing was restored' : 'The restore stopped part way: choose the file again';
        throw new Failed(`${began}. At ${step.what}: ${outcomeWords(outcome)}`);
      }
      this.#set({ kind: 'restored', notes: [...away].map((path) => missed(path, wanted)) });
    });
  }

  #busy(): boolean {
    return this.#state.kind === 'reading' || this.#state.kind === 'restoring';
  }

  /** Run `work`; what goes wrong in it is told, and what nobody foresaw is thrown on besides. */
  async #guarded(work: () => Promise<void>): Promise<void> {
    try {
      await work();
    } catch (error) {
      const foreseen = error instanceof Failed;
      const reason = foreseen ? error.message : 'Something went wrong on this page. Load it again, then take a backup.';
      this.#set({ kind: 'failed', reason });
      if (!foreseen) throw error;
    }
  }

  async #read(file: Blob): Promise<Config> {
    if (file.size > MAX_FILE) throw new Failed('This is no backup: it is too large.');
    let text: string;
    try {
      text = await file.text();
    } catch {
      throw new Failed('The file could not be read.');
    }
    const read = readBackup(text);
    if ('error' in read) throw new Failed(read.error);
    return read.config;
  }

  /** The house as the root holds it, and what could not be told of it. */
  async #take(): Promise<{ config: Config; notes: string[] }> {
    const { layout, boards, devices, weeks } = this.#effects.house();
    const root = boards.get('root');
    if (layout === null || weeks === null || root === undefined)
      throw new Failed('The root has not told its house yet. Try again.');
    if (devices.get('root')?.errors.includes('safe_mode')) {
      throw new Failed('The root is in safe mode: it shows only defaults and takes no settings. Update it first.');
    }
    const house = valuesOf(HOUSE, members((await this.#told({ type: 'read_house' })).set));
    const network = await this.#network();
    const zones: ZoneConfig[] = [];
    for (let from = 0; from < ZONES; from = (zones.at(-1)?.number ?? ZONES) + 1) {
      const told = await this.#told({ type: 'read_zone', zone: from });
      const zone = zoneOf(told);
      if (zone === null) break;
      zones.push(told.week === true ? { ...zone, week: await this.#week(zone.number) } : zone);
    }
    const shared: SharedWeekConfig[] = [];
    for (const [at, week] of weeks.entries()) {
      if (week === null) continue;
      const outcome = await this.#asked({ type: 'read_shared_week', week: at });
      const shape = outcome.kind === 'done' ? shapeOf(outcome, week.name) : null;
      if (shape === null) throw new Failed('The root did not tell a week that rooms share. Try again.');
      shared.push({ ...shape, at, zones: week.rooms });
    }
    const ports = root.ports.flatMap((mode, i) =>
      mode === null || mode === 'unconfigured' ? [] : [[i + 1, mode] as const],
    );
    const below = [...boards].filter(([path]) => path !== 'root').sort(([a], [b]) => (a < b ? -1 : 1));
    const lengths = below.flatMap(([path, { minOpen }]) => (minOpen === null ? [] : [[path, minOpen] as const]));
    const untold = below.filter(([, { minOpen }]) => minOpen === null);
    const named = (paths: readonly string[]) =>
      new Map(
        paths.flatMap((path) => {
          const name = devices.get(path)?.name ?? null;
          return name === null ? [] : [[path, name] as const];
        }),
      );
    const names = named(below.map(([path]) => path));
    const fitted = [...devices.values()]
      .filter(({ kind }) => kind === 'room_unit')
      .sort((a, b) => (a.path < b.path ? -1 : 1));
    // Only a unit on a firmware from before the limits holds one beyond them, and no restore takes it.
    const beyond: string[] = [];
    const units = fitted.flatMap(({ path, unit }) => {
      const offsets = unit?.offsets ?? null;
      if (offsets === null) return [];
      const over = beyondLimits({ ...offsets });
      for (const { key, member, shape } of over) {
        const much = show(shape, offsets[member]);
        beyond.push(
          `${roomUnit(path, zones)} has more ${key} calibration (${much}) than may be: it is not in the file. Set it anew.`,
        );
      }
      const kept = UNIT.filter((setting) => offsets[setting.member] !== 0 && !over.includes(setting));
      return [[path, Object.fromEntries(kept.map(({ member }) => [member, offsets[member]]))] as const];
    });
    const silent = fitted.filter(({ unit }) => (unit?.offsets ?? null) === null);
    return {
      config: {
        house,
        ports: new Map(ports),
        name: devices.get('root')?.name ?? '',
        minOpen: root.minOpen ?? 0,
        network,
        groups: layout,
        shared,
        boards: new Map(lengths),
        names: named(lengths.map(([path]) => path)),
        units: new Map(units),
        zones,
      },
      notes: [
        ...untold.map(
          ([path]) => `${coordinator(path, names)} did not tell its least open length: it is not in the file.`,
        ),
        ...silent.map(
          ({ path }) => `${roomUnit(path, zones)} did not tell its sensors’ calibration: it is not in the file.`,
        ),
        ...beyond,
      ],
    };
  }

  async #network(): Promise<NetworkConfig> {
    const own = await this.#told({ type: 'read_network' });
    const mqtt = await this.#told({ type: 'read_mqtt' });
    let ca = '';
    for (;;) {
      const page = atob(text((await this.#told({ type: 'read_ca', place: ca.length })).ca));
      if (page === '') break;
      ca += page;
    }
    return {
      root: flag(own.root),
      wifi: text(own.wifi),
      ntp: text(own.ntp),
      mqtt: text(mqtt.host),
      port: numberOf(mqtt.port),
      tls: flag(mqtt.tls),
      check: flag(mqtt.check),
      commands: flag(mqtt.commands),
      ca: Uint8Array.from(ca, (c) => c.charCodeAt(0)),
      user: text(mqtt.user),
      prefix: text(mqtt.prefix),
      frame: text(own.frame),
    };
  }

  async #week(zone: number): Promise<ZoneConfig['week']> {
    const outcome = await this.#asked({ type: 'read_week', zone });
    const week = outcome.kind === 'done' ? weekOf(outcome) : null;
    if (week === null) throw new Failed('The root did not tell a room’s week. Try again.');
    return week;
  }

  /** What the root tells for a read. */
  async #told(command: BackupCommand): Promise<Readonly<Record<string, unknown>>> {
    const outcome = await this.#asked(command);
    if (outcome.kind === 'refused') throw new Failed(`The house was not read. ${outcomeWords(outcome)}`);
    if (outcome.kind === 'lost') throw new Failed('The house was not read: no answer from the root. Try again.');
    return outcome.told ?? {};
  }

  /** Have the root check every step; the coordinators below that do not answer. */
  async #checked(steps: readonly Step[]): Promise<Set<string>> {
    const away = new Set<string>();
    for (const { what, command, board } of steps) {
      const outcome = await this.#asked(command, true);
      if (outcome.kind === 'done') continue;
      // A room unit's offsets were checked as the file was read: refused, there is something else on its port now.
      const calibrates = command.type === 'board_settings' && UNIT.some(({ member }) => member in command);
      const missing = ['unreachable', ...(calibrates ? ['invalid_payload'] : [])];
      if (outcome.kind === 'refused' && missing.includes(outcome.reason) && board !== undefined) {
        away.add(board);
        continue;
      }
      const why =
        outcome.kind === 'refused' && outcome.reason === 'invalid_payload'
          ? 'The root does not take what the file says there: a value is out of its range, or unknown to it.'
          : outcomeWords(outcome);
      throw new Failed(`Nothing was changed. At ${what}: ${why}`);
    }
    return away;
  }

  /** Ask, and again where no answer came or the root is busy. */
  async #asked(command: Command, dry = false): Promise<Outcome> {
    for (let tried = 1; ; tried += 1) {
      const outcome = await this.#effects.ask(command, dry);
      const busy = outcome.kind === 'refused' && outcome.reason === 'busy';
      if ((outcome.kind !== 'lost' && !busy) || tried >= (busy ? BUSY_TRIES : TRIES)) return outcome;
      await new Promise<void>((resolve) => {
        this.#effects.after(AGAIN_MS, resolve);
      });
    }
  }

  #set(state: State): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
