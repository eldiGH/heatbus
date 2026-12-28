// The live feed's messages, as the root sends them (`heatbus_node::admin::feed`,
// and the tree's in `heatbus_node::admin::watch`): JSON objects, each with a
// `type`. A type this page does not know is kept as `unknown`, so a newer root
// does not break an older page. Each is checked whole: one malformed is dropped.

import type { Nearby } from './nearby.ts';
import { type Layout, decodeLayout } from './layout.ts';
import { type SharedWeeks, decodeSharedWeeks } from './shared.ts';

/** The first message, when the feed opens. */
export interface Hello {
  type: 'hello';
  /** The root's firmware, `[major, minor]`. */
  firmware: [number, number];
  /** The protocol it speaks, `[major, minor]`: not shown, since the firmware fixes it; kept to tell a root of another major. */
  protocol: [number, number];
  /** When this session logged in, in ms since the Unix epoch. */
  login: number;
  /** The page the root serves now, by the files its entry loads (`lib/renew.ts`); `null` where it does not say. */
  page: string | null;
}

/** The root's clock, once a second. */
export interface Clock {
  type: 'clock';
  /** Its time, in ms since the Unix epoch; `null` while it is not set. */
  utc: number | null;
  /** Whether something set is still on its way down the tree (`down_pending`). */
  down: boolean;
}

/** What a zone is to be, as MQTT's state names it: its loop held by a room unit, `null` where none regulates it. */
export type Regulation = 'ok' | 'boot' | 'holding' | 'lost';

/** A zone in use: one with a room unit or a name (`heatbus_node::admin::watch`). */
export interface Zone {
  type: 'zone';
  /** Its number, from 0. */
  zone: number;
  /** Its room unit's path from the root (`"2-1"`), `null` for none. */
  unit: string | null;
  name: string | null;
  /** Its limits, °C: a setpoint is kept within them. */
  min: number;
  max: number;
  /** Whether its condensation guard runs (§10.5), how far above the dew point it keeps the room, K, and the most it heats to for that, °C. */
  guard: boolean;
  guardMargin: number;
  guardMax: number;
  /** After how long a change at its wall goes back at the latest, s, 0 where it stays (§8.7); and what the wall can
   * set, °C, `null` where that is as low or as high as the room itself. */
  wallHold: number;
  wallMin: number | null;
  wallMax: number | null;
  /** What opens and closes its loops where it has no unit (`onDuty` in `lib/format.ts`): nothing yet, or the clock
   * alone; and the share of the time they are open then, %. */
  control: 'room_unit' | 'duty_cycle';
  share: number;
  /** When time alone opens or closes its loops next, by the root's clock, in ms since the Unix epoch: on that duty
   * cycle, heating blind, or open only as a loop opens for at least 15 min (§10.3). `null` where it does not, or a
   * clock is not set. */
  switchAt: number | null;
  /** Where its loops are (§10.2): the coordinator whose actuator channels they are on, those channels, bit c for
   * channel c, 0 for none, and those of them whose actuators are normally closed
   * or normally open whatever the house's are. */
  board: string;
  channels: number;
  nc: number;
  no: number;
  /** How long the loop on each of those channels is, m, by channel; none for one unknown. */
  lengths: ReadonlyMap<number, number>;
  /** A number that moves whenever its week changes: the week is then read again (`lib/week.ts`). */
  week: number;
  /** Whether that week changes nothing: Normal applies all through, and the room keeps one temperature. */
  flat: boolean;
  /** Its normal temperature, the first of its levels, °C. */
  normal: number;
  /** What the unit applies now, °C. */
  setpoint: number | null;
  /** What the loop regulates to, °C: the setpoint, or the condensation guard's floor. */
  target: number | null;
  /** Where the setpoint comes from (`SetpointSource`: `normal`, `schedule`, `hold`, `no_clock`), while regulated. */
  source: string | null;
  /** A hold running: when it ends, and the setpoint then. */
  hold: { until: number; then: number | null } | null;
  /** The schedule's next change: when, and to what. */
  next: { at: number; setpoint: number } | null;
  /** The room's temperature, °C. */
  current: number | null;
  /** The room's humidity, %. */
  humidity: number | null;
  /** The loop's share of time open, 0 to 1 (as MQTT's, §13.6). */
  duty: number;
  /** Whether its loop is open now. */
  open: boolean;
  regulation: Regulation | null;
  condensationFloor: number | null;
  condensationCapped: boolean;
  /** Its base lies outside its limits, and applies clamped. */
  clamped: boolean;
  /** Its unit does not answer. */
  stale: boolean;
}

/** A device the root holds, or the root itself (`path` `"root"`). */
export interface Device {
  type: 'device';
  path: string;
  kind: 'room_unit' | 'coordinator';
  /** What a coordinator is called, as the root keeps it for that place in the tree; `null` for none, and for a room
   * unit, which goes by its room's. */
  name: string | null;
  stale: boolean;
  /** Its firmware, `major.minor`; `null` before it was read. */
  firmware: string | null;
  /** The names of its error flags raised (`docs/registers.md`). */
  errors: string[];
  /** Its readings, a room unit's; each `null` where it has none. */
  readings: Readings | null;
  /** When the root last read it, in ms since the Unix epoch, while it is stale; `null` while it answers or that is not known. */
  since: number | null;
  /** Its board's actuator channels in their order, a coordinator's; `null` for a room unit, or a root that tells none. */
  channels: Channel[] | null;
  /** How many errors it counted since its start; `null` where that is not known. */
  errorCount: number | null;
  /** When it last started, in ms since the Unix epoch by the root's clock; `null` where that is not known. */
  started: number | null;
  /** Its last error since its start, by its code's name (`ErrorCode`), and when, where that is known: its age counts
   * no further than 18 h. `null` for none. */
  lastError: { code: string; at: number | null } | null;
  /** How many polls of it failed on the coordinator whose port it is on, since that one started; 255 is that or more.
   * `null` where that is not known, as for the root. */
  failedPolls: number | null;
  /** How often the root saw it start anew since the root's own start; `null` where that is not known, as for the
   * root itself. */
  restarts: number | null;
  /** Its last crash; `null` for none known. */
  crash: Crash | null;
  /** A room unit's own state; `null` for a coordinator. */
  unit: UnitState | null;
}

/** A room unit's calibration offsets, each added to what its sensor reads, by its name in the feed. */
export interface Offsets {
  /** K. */
  cal_temp: number;
  /** % of relative humidity. */
  cal_rh: number;
  /** ppm. */
  cal_co2: number;
  /** Pa. */
  cal_pressure: number;
}

/** What a room unit tells of itself beside its readings; each `null` where it is not known. */
export interface UnitState {
  /** Its supply, V. */
  supply: number | null;
  /** Its chip's temperature, °C. */
  chip: number | null;
  /** Whether every sensor it has is healthy. */
  sensorsOk: boolean | null;
  /** Which sensors it has, and which of those work: masks, a bit a sensor (`SensorFlags`, `lib/unit.ts`). */
  fitted: number | null;
  healthy: number | null;
  /** Its calibration offsets. */
  offsets: Offsets | null;
}

/** What one actuator channel of a coordinator's board does (§6.2). */
export interface Channel {
  /** The zone whose loops it opens and closes, by number; `null` for none. */
  zone: number | null;
  /** Whether its actuators are normally closed, fed to open; else normally open, fed to close. */
  nc: boolean;
  /** Whether its loop is to be open: `kept_open` where only the minimum open pipe length holds it open (§10.6). */
  valve: 'closed' | 'open' | 'kept_open';
  /** Whether its actuators are fed: `waiting` where they are to be, one channel switched on at a time. */
  feed: 'off' | 'on' | 'waiting';
  /** When one that waits gets its turn, in ms since the Unix epoch by the root's clock; `null` where it does not wait, or
   * that is not known. */
  turn: number | null;
  /** Until when it is opened or closed by hand, as `valve` says (`lib/valvetest.ts`), by the root's clock: `until` is
   * `null` where that is not known, `room` is whether every loop of its room is; `null` for one that does what its room
   * needs. */
  test: { until: number | null; room: boolean } | null;
}

/** A room unit's readings. */
export interface Readings {
  /** °C. */
  temperature: number | null;
  /** %. */
  humidity: number | null;
  /** ppm. */
  co2: number | null;
  /** The VOC and NOx indices (Sensirion's: 100 and 1 are the usual air). */
  voc: number | null;
  nox: number | null;
  /** Pa. */
  pressure: number | null;
  /** lx. */
  lux: number | null;
}

/** What a coordinator's rollout does on one port (`RolloutState`, docs/registers.md). */
export type RolloutState = 'done' | 'holding' | 'settling' | 'sending' | 'paused' | 'halted';

/** The rollout on one of a coordinator's ports: what its device's update waits for. */
export interface PortRollout {
  state: RolloutState;
  /** How much of the image the device has, %, while it is sent or held; else `null`. */
  progress: number | null;
  /** Whether the device failed the image: not offered it again until a retry. */
  failed: boolean;
  /** Why it did, by name (`UpdateError`), or `cut_off` or `on_trial` where it is to get the image later; `null` where nothing did. */
  error: string | null;
}

/** A coordinator's rollout of the release it carries (§12.7): one a coordinator, the root's under `"root"`. */
export interface Rollout {
  type: 'rollout';
  /** The coordinator's path. */
  path: string;
  /** The release's version, `major.minor`; `null` where it carries none. */
  version: string | null;
  /** Whether it is held: nothing new is sent, and no device boots an image it holds. */
  paused: boolean;
  /** Each port's, port 1's first; `null` for a port with no device the release is for. */
  ports: (PortRollout | null)[];
}

/** What a coordinator's port does (`PortMode`, docs/registers.md). */
export type PortMode = 'unconfigured' | 'room_unit' | 'uplink_slave' | 'uplink_master' | 'actuator_out';

/** A coordinator's own settings, its board's (`lib/board.ts`): one a coordinator, the root's under `"root"`. */
export interface Board {
  type: 'board';
  /** The coordinator's path. */
  path: string;
  /** Each port's mode, port 1's first; `null` for one the root does not know. */
  ports: (PortMode | null)[];
  /** The ports that can take each mode, bit p − 1 for port p; every port can be `unconfigured`. */
  takes: Record<Exclude<PortMode, 'unconfigured'>, number>;
  /** The port its parent is on; `null` for the root, or while none has heard one. */
  uplink: number | null;
  /** The least length of loops its manifold keeps open, m, 0 for none; `null` where its firmware takes no settings. */
  minOpen: number | null;
}

/** Where the root's own update stands (`UpdateState`): the image it takes itself. */
export interface Update {
  type: 'update';
  state: 'idle' | 'receiving' | 'ready' | 'failed' | 'trial';
  /** Why its last transfer or trial failed, by name (`UpdateError`); `none` for no failure. */
  error: string;
  /** The version of the image received or being received, or of the one that failed; `null` for none. */
  version: string | null;
  /** How many bytes of its `size` it has. */
  received: number;
  size: number;
  /** For how many seconds it has tried the image it runs; `null` when it does not, or a root that does not say. */
  trial: number | null;
}

/** The rooms' groups and their order (`lib/layout.ts`): as the feed opens, and when they change. */
export interface LaidOut {
  type: 'layout';
  layout: Layout;
}

/** What every room unit's glass shows (§9.5), each by its value's name in the register map. */
export interface Glass {
  language: string;
  /** What the top of its screens shows. */
  clock_show: string;
  time_format: string;
  date_format: string;
  /** The colour of what can be set. */
  accent: string;
}

/** The house's time zone (§8.1), under its registers' names (`lib/timezone.ts`). */
export interface TimeZone {
  /** Its offset from UTC outside summer time, minutes, east positive. */
  tz_offset: number;
  /** What summer time adds, minutes; 0 for none. */
  dst_save: number;
  /** The day it starts, month × 100 + week × 10 + weekday (week 5 the last, weekday 0 Sunday), and when, minutes after midnight in standard time. */
  dst_start: number;
  dst_start_time: number;
  /** The day it ends, and when, in summer time. */
  dst_end: number;
  dst_end_time: number;
}

/** Which way an actuator works without power (`ActuatorType`, docs/registers.md). */
export type ActuatorType = 'normally_open' | 'normally_closed';

/** The house's settings: as the feed opens, and when they change. */
export interface HouseSettings {
  type: 'house';
  glass: Glass;
  /** Which way its actuators work, but for the channels with a type of their own. */
  actuators: ActuatorType;
  timeZone: TimeZone;
}

/** The root's Wi-Fi and time server (`lib/network.ts`): as the feed opens, and when they change. */
export interface Network {
  type: 'network';
  /** The Wi-Fi network set, by name; `null` for none. */
  wifi: string | null;
  /** Whether it has no password. */
  open: boolean;
  /** Where the Wi-Fi stands (`WifiState`, docs/registers.md). */
  state: string;
  /** The root's address on it. */
  address: string | null;
  /** The time server set; `null` where the network's own is taken. */
  ntp: string | null;
  /** Where the server last asked came from (`NtpSource`), and its address. */
  ntp_source: string;
  ntp_address: string | null;
  /** Moves with every search for the networks around (`lib/nearby.ts`). */
  scans: number;
  /** Whether another Wi-Fi is on trial. */
  trying: boolean;
  /** The last Wi-Fi tried from the page since the root started, and how that ended (`trial::Outcome`). */
  tried: { wifi: string; outcome: string } | null;
}

/** The root's MQTT broker (`lib/mqtt.ts`): as the feed opens, and when its settings or the link to it change. */
export interface Mqtt {
  type: 'mqtt';
  /** The broker set; `null` for none, which leaves MQTT off. */
  host: string | null;
  /** The port set; `null` for MQTT's own, 1883, or 8883 over TLS. */
  port: number | null;
  tls: boolean;
  /** Whether its certificate is checked. */
  check: boolean;
  /** Whether the root takes commands from it, or only publishes. */
  commands: boolean;
  /** Whether the owner's own root certificate is trusted too. */
  ca: boolean;
  user: string | null;
  /** Whether a password is set: the root never tells which. */
  password: boolean;
  /** What every topic starts with. */
  prefix: string;
  /** Where the link stands (`MqttState`, docs/registers.md). */
  state: string;
  /** Why the last try did not get online, kept while the next is made. */
  failed: string | null;
}

/** Away in every room (§8.7, `lib/absence.ts`): as the feed opens, and when it changes. */
export interface Away {
  type: 'away';
  /** The temperature it runs at, or last did, °C. */
  value: number;
  /** When it ends; `null` where none runs. */
  until: number | null;
  /** The zones that follow it. */
  rooms: readonly number[];
  /** Those not known to have it yet; where it was ended, not known to be rid of it. */
  waiting: readonly number[];
}

/** The weeks that rooms share (§8.7, `lib/shared.ts`): as the feed opens, and when they change. */
export interface Weeks {
  type: 'weeks';
  weeks: SharedWeeks;
}

/** What the page is served under (`lib/certificate.ts`): as the feed opens, and when it changes. */
export interface Certificate {
  type: 'certificate';
  /** Whether it is the owner's own rather than the root's, self-signed. */
  own: boolean;
  /** The names it is for, where it is the owner's: domain names, wildcards and addresses. */
  names: string[];
  /** How many more there are. */
  more: number;
  /** When it ends, in ms, where it is the owner's. */
  until: number | null;
  /** Its SHA-256 in hex; `null` while there is none. */
  fingerprint: string | null;
}

/** A zone no longer in use, or a device no longer held. */
export interface Gone {
  type: 'gone';
  /** Which: a zone's number, or a device's path. */
  what: { zone: number } | { path: string };
}

/** The root's answer to what the page asked (`lib/control.ts`). */
export interface Result {
  type: 'result';
  /** The ask's `id`. */
  id: number;
  /** Why it was refused, the root's name for it; `null` where it was done. */
  error: string | null;
  /** The zone's week, where one was asked for (`lib/week.ts`); else `null`. */
  cells: string | null;
  /** Its levels' temperatures, with the week; else `null`. */
  levels: readonly unknown[] | null;
  /** Where each of its levels was last changed from, with the week; else `null`. */
  changed: readonly unknown[] | null;
  /** Networks around the root, where those were asked for; else `null`. */
  networks: Nearby[] | null;
  /** Whatever else it carries: what a backup reads, checked there (`lib/restore.ts`). */
  told: Readonly<Record<string, unknown>>;
}

/** A message of a type this page does not know. */
export interface Unknown {
  type: 'unknown';
  /** The type it gave. */
  name: string;
}

/** A message from the root. */
export type Message =
  | Hello
  | Clock
  | Zone
  | Device
  | Rollout
  | Board
  | Update
  | LaidOut
  | HouseSettings
  | Network
  | Mqtt
  | Certificate
  | Away
  | Weeks
  | Gone
  | Result
  | Unknown;

/** A `[major, minor]` pair, or `null`. */
function version(value: unknown): [number, number] | null {
  if (!Array.isArray(value) || value.length !== 2) return null;
  const [major, minor] = value as unknown[];
  return Number.isInteger(major) && Number.isInteger(minor) ? [major as number, minor as number] : null;
}

/** An ISO 8601 time in ms since the epoch, or `null`. */
function time(value: unknown): number | null {
  if (typeof value !== 'string') return null;
  const ms = Date.parse(value);
  return Number.isNaN(ms) ? null : ms;
}

/** A number or `null`; `undefined` where it is neither. */
function numberOrNull(value: unknown): number | null | undefined {
  if (value === null) return null;
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

/** An object's members, or `null` where it is not an object. */
function members(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Reads members that may be `null`, remembering whether one was neither that nor its type. */
class Fields {
  ok = true;
  readonly #m: Record<string, unknown>;
  constructor(m: Record<string, unknown>) {
    this.#m = m;
  }
  /** Member `key`, a number or `null`. */
  number(key: string): number | null {
    const v = numberOrNull(this.#m[key]);
    if (v === undefined) this.ok = false;
    return v ?? null;
  }
  /** Member `key`, a string or `null`. */
  string(key: string): string | null {
    const v = this.#m[key];
    if (v === null || typeof v === 'string') return v;
    this.ok = false;
    return null;
  }
}

const REGULATIONS: readonly string[] = ['ok', 'boot', 'holding', 'lost'] satisfies Regulation[];

function zone(m: Record<string, unknown>, k: number): Zone | null {
  const f = new Fields(m);
  const unit = f.string('unit');
  const name = f.string('name');
  const setpoint = f.number('setpoint');
  const target = f.number('target');
  const source = f.string('source');
  const current = f.number('current');
  const humidity = f.number('humidity');
  const floor = f.number('condensation_floor');
  const regulation = f.string('regulation');
  const { flat, normal, min, max, week, duty, open, stale, clamped, condensation_capped: capped } = m;
  if (!f.ok) return null;
  if (typeof flat !== 'boolean') return null;
  if (typeof normal !== 'number' || typeof duty !== 'number') return null;
  if (typeof min !== 'number' || typeof max !== 'number') return null;
  if (typeof week !== 'number') return null;
  const { guard, guard_margin: guardMargin, guard_max: guardMax } = m;
  if (typeof guard !== 'boolean' || typeof guardMargin !== 'number' || typeof guardMax !== 'number') return null;
  const wallHold = m.wall_hold;
  const [wallMin, wallMax] = [numberOrNull(m.wall_min), numberOrNull(m.wall_max)];
  if (typeof wallHold !== 'number' || wallMin === undefined || wallMax === undefined) return null;
  const { control, share } = m;
  const switchAt = m.switch_at === null ? null : time(m.switch_at);
  if (control !== 'room_unit' && control !== 'duty_cycle') return null;
  if (typeof share !== 'number' || (m.switch_at !== null && switchAt === null)) return null;
  const { board, channels, channels_nc: nc, channels_no: no } = m;
  if (typeof board !== 'string' || !isMask(channels) || !isMask(nc) || !isMask(no)) return null;
  const lengths = lengthsOf(channels, m.lengths);
  if (lengths === null) return null;
  if (typeof open !== 'boolean' || typeof stale !== 'boolean') return null;
  if (typeof clamped !== 'boolean' || typeof capped !== 'boolean') return null;
  if (regulation !== null && !REGULATIONS.includes(regulation)) return null;
  let hold: Zone['hold'] = null;
  if (m.hold !== null) {
    const h = members(m.hold);
    const until = time(h?.until);
    const then = numberOrNull(h?.then);
    if (until === null || then === undefined) return null;
    hold = { until, then };
  }
  let next: Zone['next'] = null;
  if (m.next !== null) {
    const n = members(m.next);
    const at = time(n?.at);
    const to = n?.setpoint;
    if (at === null || typeof to !== 'number') return null;
    next = { at, setpoint: to };
  }
  return {
    type: 'zone',
    zone: k,
    unit,
    name,
    min,
    max,
    guard,
    guardMargin,
    guardMax,
    wallHold,
    wallMin,
    wallMax,
    control,
    share,
    switchAt,
    board,
    channels,
    nc,
    no,
    lengths,
    week,
    flat,
    normal,
    setpoint,
    target,
    source,
    hold,
    next,
    current,
    humidity,
    duty,
    open,
    regulation: regulation as Regulation | null,
    condensationFloor: floor,
    condensationCapped: capped,
    clamped,
    stale,
  };
}

/** The lengths of the loops on `channels`, a mask, by channel, from `value`, which has one for each, the lowest
 * channel's first, `null` for one unknown; `null` where it is not that. */
export function lengthsOf(channels: number, value: unknown): ReadonlyMap<number, number> | null {
  const on = channelsIn(channels);
  if (!Array.isArray(value) || value.length !== on.length) return null;
  const lengths = new Map<number, number>();
  for (const [i, channel] of on.entries()) {
    const length: unknown = value[i];
    if (typeof length === 'number') lengths.set(channel, length);
    else if (length !== null) return null;
  }
  return lengths;
}

/** The channels in `mask`, bit c for channel c, the lowest first. */
export function channelsIn(mask: number): number[] {
  return Array.from({ length: 32 }, (_, channel) => channel).filter((c) => Math.floor(mask / 2 ** c) % 2 === 1);
}

/** A device's last crash, as it kept it for its next start (`heatbus_node::crash`). */
export interface Crash {
  /** How it ended the device: a check that failed, an instruction the processor refused, or the watchdog's reset
   * with nothing recorded. */
  kind: 'panic' | 'fault' | 'hang';
  /** The firmware that crashed; `null` where that is not known. */
  version: string | null;
  /** For how long it had run, in seconds; 65535 is that or more. */
  ran: number;
  /** How many times the device started since; 1 where its last start followed the crash, 255 is that or more. */
  starts: number;
  /** A panic: the hash of its source file's path; a fault: the instruction's address. */
  place: number;
  /** A panic's line. */
  line: number;
}

const CRASHES: readonly string[] = ['panic', 'fault', 'hang'] satisfies Crash['kind'][];

/** The crash of a device's `crash` member: `null` for none; `undefined` where it is malformed. */
function crash(value: unknown): Crash | null | undefined {
  // A root of an earlier build tells none.
  if (value === undefined || value === null) return null;
  const m = members(value);
  if (!m || typeof m.kind !== 'string' || !CRASHES.includes(m.kind)) return undefined;
  const { version, ran, starts, place, line } = m;
  if (version !== null && typeof version !== 'string') return undefined;
  if (![ran, starts, place, line].every(isMask)) return undefined;
  return { kind: m.kind as Crash['kind'], version, ran, starts, place, line } as Crash;
}

/** Whether `value` is a mask of a board's channels. */
function isMask(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0;
}

/** Between two channels switched on, ms: a copy of `heatbus_node::outputs::SWITCH_ON_INTERVAL_S`. */
const TURN_MS = 30_000;

/** The channels of a coordinator's `channels` member; `null` where it is malformed. */
function channels(value: unknown): Channel[] | null {
  const m = members(value);
  if (!m || !Array.isArray(m.zones)) return null;
  const { nc, open, kept, fed, waiting } = m;
  const masks = [nc, open, kept, fed, waiting];
  if (!masks.every(isMask)) return null;
  // A mask has 32 bits, so `>>>`, not a division.
  const has = (mask: unknown, channel: number) => (((mask as number) >>> channel) & 1) === 1;
  // What is tested by hand: a channel, or every one of a room's.
  const told = m.test === undefined || m.test === null ? null : members(m.test);
  if (told === null && m.test !== undefined && m.test !== null) return null;
  const until = told === null || told.until === null ? null : time(told.until);
  if (told !== null && told.until !== null && until === null) return null;
  const [one, room] = [told?.channel ?? null, told?.zone ?? null];
  if (told !== null && !(one === null ? isMask(room) : isMask(one) && room === null)) return null;
  const next = m.next === null ? null : time(m.next);
  if (m.next !== null && next === null) return null;
  const list: Channel[] = [];
  for (const [channel, zone] of (m.zones as unknown[]).entries()) {
    if (zone !== null && !(typeof zone === 'number' && Number.isInteger(zone) && zone >= 0)) return null;
    const tested = channel === one || (zone !== null && zone === room);
    list.push({
      zone,
      nc: has(nc, channel),
      valve: has(kept, channel) ? 'kept_open' : has(open, channel) ? 'open' : 'closed',
      feed: has(fed, channel) ? 'on' : has(waiting, channel) ? 'waiting' : 'off',
      turn: null,
      test: tested ? { until, room: one === null } : null,
    });
  }
  // Those tested get their turn first, then the lowest, one more every 30 s.
  const waits = list.filter((channel) => channel.feed === 'waiting');
  const order = [...waits.filter((channel) => channel.test), ...waits.filter((channel) => !channel.test)];
  for (const [turn, channel] of order.entries()) channel.turn = next === null ? null : next + turn * TURN_MS;
  return list;
}

function device(m: Record<string, unknown>, path: string): Device | null {
  const { kind, stale, errors } = m;
  const f = new Fields(m);
  const firmware = f.string('fw_version');
  // What a root of an earlier build, or the root of itself, does not tell is not known.
  const told = (key: string) => (m[key] === undefined ? null : f.number(key));
  if (kind !== 'room_unit' && kind !== 'coordinator') return null;
  if (typeof stale !== 'boolean') return null;
  if (!Array.isArray(errors) || !errors.every((e) => typeof e === 'string')) return null;
  const readings =
    kind === 'room_unit'
      ? {
          temperature: f.number('temperature'),
          humidity: f.number('humidity'),
          co2: f.number('co2'),
          voc: told('voc'),
          nox: told('nox'),
          pressure: f.number('pressure'),
          lux: f.number('lux'),
        }
      : null;
  // The root's own has no `since`; a root of an earlier build tells neither.
  const silent = m.since ?? null;
  const since = silent === null ? null : time(silent);
  if (silent !== null && since === null) return null;
  const boardTold = kind === 'coordinator' ? m.channels : undefined;
  const board = boardTold === undefined ? null : channels(boardTold);
  if (boardTold !== undefined && board === null) return null;
  const errorCount = told('error_count');
  const millivolts = kind === 'room_unit' ? told('v_supply') : null;
  const chip = kind === 'room_unit' ? told('temp_mcu') : null;
  const sensors = m.sensors_ok ?? null;
  const [fitted, healthy] = [told('fitted'), told('healthy')];
  const [cal_temp, cal_rh, cal_co2, cal_pressure] = [
    told('cal_temp'),
    told('cal_rh'),
    told('cal_co2'),
    told('cal_pressure'),
  ] as const;
  const [failedPolls, restarts] = [told('failed_polls'), told('restarts')];
  // A time, or `null`; what is neither is malformed.
  const when = (key: string): number | null | undefined => {
    const value = m[key] ?? null;
    return value === null ? null : (time(value) ?? undefined);
  };
  const [started, errorAt] = [when('started'), when('last_error_at')];
  const code = m.last_error ?? null;
  if (started === undefined || errorAt === undefined || (code !== null && typeof code !== 'string')) return null;
  if (!f.ok || (sensors !== null && typeof sensors !== 'boolean')) return null;
  const offsets =
    cal_temp === null || cal_rh === null || cal_co2 === null || cal_pressure === null
      ? null
      : { cal_temp, cal_rh, cal_co2, cal_pressure };
  const supply = millivolts === null ? null : millivolts / 1000;
  const unit = kind === 'room_unit' ? { supply, chip, sensorsOk: sensors, fitted, healthy, offsets } : null;
  const lastError = code === null ? null : { code, at: errorAt };
  const crashed = crash(m.crash);
  if (crashed === undefined) return null;
  // A root of an earlier build tells none.
  const name = m.name ?? '';
  if (typeof name !== 'string') return null;
  return {
    type: 'device',
    path,
    kind,
    name: kind === 'coordinator' && name !== '' ? name : null,
    stale,
    firmware,
    errors,
    readings,
    since,
    channels: board,
    errorCount,
    started,
    lastError,
    failedPolls,
    restarts,
    crash: crashed,
    unit,
  };
}

const ROLLOUT_STATES: readonly string[] = [
  'done',
  'holding',
  'settling',
  'sending',
  'paused',
  'halted',
] satisfies RolloutState[];

/** One port's entry of a `rollout` message; `undefined` where it is malformed. */
function portRollout(value: unknown): PortRollout | null | undefined {
  if (value === null) return null;
  if (!Array.isArray(value) || value.length !== 4) return undefined;
  const [state, told, failed, error] = value as unknown[];
  const progress = numberOrNull(told);
  if (typeof state !== 'string' || progress === undefined || typeof failed !== 'boolean') return undefined;
  if (error !== null && typeof error !== 'string') return undefined;
  // A port with nothing to do but a device that failed.
  if (state === 'none') return failed ? { state: 'done', progress: null, failed, error } : null;
  return ROLLOUT_STATES.includes(state) ? { state: state as RolloutState, progress, failed, error } : undefined;
}

function rollout(m: Record<string, unknown>, path: string): Rollout | null {
  const f = new Fields(m);
  const version = f.string('version');
  if (!f.ok || typeof m.paused !== 'boolean' || !Array.isArray(m.ports)) return null;
  const ports = (m.ports as unknown[]).map(portRollout);
  if (!ports.every((port) => port !== undefined)) return null;
  return { type: 'rollout', path, version, paused: m.paused, ports };
}

const PORT_MODES: readonly string[] = [
  'unconfigured',
  'room_unit',
  'uplink_slave',
  'uplink_master',
  'actuator_out',
] satisfies PortMode[];

/** Whether `value` is a port's mode, or `null`. */
function isPortMode(value: unknown): value is PortMode | null {
  return value === null || (typeof value === 'string' && PORT_MODES.includes(value));
}

function board(m: Record<string, unknown>, path: string): Board | null {
  const f = new Fields(m);
  const uplink = f.number('uplink');
  const minOpen = f.number('min_open');
  const { room_unit, uplink_slave, uplink_master, actuator_out } = members(m.takes) ?? {};
  if (!f.ok || !Array.isArray(m.ports)) return null;
  if (!isMask(room_unit) || !isMask(uplink_slave) || !isMask(uplink_master) || !isMask(actuator_out)) return null;
  const ports = m.ports as unknown[];
  if (!ports.every(isPortMode)) return null;
  return {
    type: 'board',
    path,
    ports,
    takes: { room_unit, uplink_slave, uplink_master, actuator_out },
    uplink,
    minOpen,
  };
}

const UPDATE_STATES: readonly string[] = ['idle', 'receiving', 'ready', 'failed', 'trial'] satisfies Update['state'][];

function update(m: Record<string, unknown>): Update | null {
  const { state, error, received, size } = m;
  const f = new Fields(m);
  const version = f.string('version');
  if (!f.ok || typeof state !== 'string' || !UPDATE_STATES.includes(state) || typeof error !== 'string') return null;
  if (typeof received !== 'number' || typeof size !== 'number') return null;
  const trial = m.trial === undefined ? null : numberOrNull(m.trial);
  if (trial === undefined) return null;
  return { type: 'update', state: state as Update['state'], error, version, received, size, trial };
}

function network(m: Record<string, unknown>): Network | null {
  const f = new Fields(m);
  const [wifi, address, ntp, ntp_address] = ['wifi', 'address', 'ntp', 'ntp_address'].map((key) => f.string(key));
  const { open, state, ntp_source, scans, trying } = m;
  if (
    !f.ok ||
    typeof trying !== 'boolean' ||
    typeof scans !== 'number' ||
    typeof open !== 'boolean' ||
    typeof state !== 'string' ||
    typeof ntp_source !== 'string'
  )
    return null;
  let tried: Network['tried'] = null;
  if (m.tried !== null) {
    const { wifi: name, outcome } = members(m.tried) ?? {};
    if (typeof name !== 'string' || typeof outcome !== 'string') return null;
    tried = { wifi: name, outcome };
  }
  return {
    type: 'network',
    wifi: wifi ?? null,
    open,
    state,
    address: address ?? null,
    ntp: ntp ?? null,
    ntp_source,
    ntp_address: ntp_address ?? null,
    scans,
    trying,
    tried,
  };
}

function mqtt(m: Record<string, unknown>): Mqtt | null {
  const f = new Fields(m);
  const [host, user, failed] = ['host', 'user', 'failed'].map((key) => f.string(key));
  const port = f.number('port');
  const { tls, check, commands, ca, password, prefix, state } = m;
  if (
    !f.ok ||
    typeof tls !== 'boolean' ||
    typeof check !== 'boolean' ||
    typeof commands !== 'boolean' ||
    typeof ca !== 'boolean' ||
    typeof password !== 'boolean' ||
    typeof prefix !== 'string' ||
    typeof state !== 'string'
  )
    return null;
  return {
    type: 'mqtt',
    host: host ?? null,
    port,
    tls,
    check,
    commands,
    ca,
    user: user ?? null,
    password,
    prefix,
    state,
    failed: failed ?? null,
  };
}

/** Whether `value` is a list of zones' numbers. */
function isZones(value: unknown): value is number[] {
  return Array.isArray(value) && value.every((k) => Number.isInteger(k));
}

function away(m: Record<string, unknown>): Away | null {
  const { value, rooms, waiting } = m;
  const until = m.until === null ? null : time(m.until);
  if (typeof value !== 'number' || (m.until !== null && until === null)) return null;
  return isZones(rooms) && isZones(waiting) ? { type: 'away', value, until, rooms, waiting } : null;
}

function certificate(m: Record<string, unknown>): Certificate | null {
  const f = new Fields(m);
  const [names, fingerprint] = ['names', 'fingerprint'].map((key) => f.string(key));
  const { own, more } = m;
  const until = m.until === null ? null : time(m.until);
  if (!f.ok || typeof own !== 'boolean' || typeof more !== 'number') return null;
  if (own && until === null) return null;
  return {
    type: 'certificate',
    own,
    names: names ? names.split(' ') : [],
    more,
    until,
    fingerprint: fingerprint ?? null,
  };
}

/** The networks a result lists, each `[name, signal, whether open]`; `null` for anything else. */
function nearby(value: unknown): Nearby[] | null {
  if (!Array.isArray(value)) return null;
  const list: Nearby[] = [];
  for (const entry of value as unknown[]) {
    if (!Array.isArray(entry)) return null;
    const [ssid, rssi, open] = entry as unknown[];
    if (typeof ssid !== 'string' || typeof rssi !== 'number' || typeof open !== 'boolean') return null;
    list.push({ ssid, rssi, open });
  }
  return list;
}

/** The message `text` holds, or `null` where it is not one the root sends. */
export function parse(text: string): Message | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof value !== 'object' || value === null) return null;
  const m = value as Record<string, unknown>;
  switch (m.type) {
    case 'hello': {
      const firmware = version(m.firmware);
      const protocol = version(m.protocol);
      const login = time(m.login);
      const page = typeof m.page === 'string' ? m.page : null;
      return firmware && protocol && login !== null ? { type: 'hello', firmware, protocol, login, page } : null;
    }
    case 'clock': {
      const down = m.down;
      if (typeof down !== 'boolean') return null;
      if (m.utc === null) return { type: 'clock', utc: null, down };
      const utc = time(m.utc);
      return utc === null ? null : { type: 'clock', utc, down };
    }
    case 'zone': {
      const k = m.zone;
      if (typeof k !== 'number' || !Number.isInteger(k) || k < 0) return null;
      return m.gone === true ? { type: 'gone', what: { zone: k } } : zone(m, k);
    }
    case 'device': {
      const path = m.path;
      if (typeof path !== 'string' || path === '') return null;
      return m.gone === true ? { type: 'gone', what: { path } } : device(m, path);
    }
    case 'rollout':
      return typeof m.path === 'string' && m.path !== '' ? rollout(m, m.path) : null;
    case 'board':
      return typeof m.path === 'string' && m.path !== '' ? board(m, m.path) : null;
    case 'update':
      return update(m);
    case 'layout': {
      const layout = typeof m.layout === 'string' ? decodeLayout(m.layout) : null;
      return layout && { type: 'layout', layout };
    }
    case 'house': {
      const { language, clock_show, time_format, date_format, accent } = m;
      const names = [language, clock_show, time_format, date_format, accent];
      if (!names.every((name) => typeof name === 'string')) return null;
      const { tz_offset, dst_save, dst_start, dst_start_time, dst_end, dst_end_time } = m;
      const zone = { tz_offset, dst_save, dst_start, dst_start_time, dst_end, dst_end_time };
      if (!Object.values(zone).every((n) => Number.isInteger(n))) return null;
      const glass = { language, clock_show, time_format, date_format, accent } as Glass;
      const { actuator_type: actuators } = m;
      if (actuators !== 'normally_open' && actuators !== 'normally_closed') return null;
      return { type: 'house', glass, actuators, timeZone: zone as TimeZone };
    }
    case 'network':
      return network(m);
    case 'mqtt':
      return mqtt(m);
    case 'certificate':
      return certificate(m);
    case 'away':
      return away(m);
    case 'weeks': {
      const weeks = decodeSharedWeeks(m.weeks);
      return weeks && { type: 'weeks', weeks };
    }
    case 'result': {
      const { id, error, cells, levels, changed, networks: found } = m;
      const known = ['type', 'id', 'error', 'cells', 'levels', 'changed', 'networks'];
      const told = Object.fromEntries(Object.entries(m).filter(([key]) => !known.includes(key)));
      if (typeof id !== 'number' || !Number.isInteger(id)) return null;
      if (cells !== undefined && typeof cells !== 'string') return null;
      if (levels !== undefined && !Array.isArray(levels)) return null;
      if (changed !== undefined && !Array.isArray(changed)) return null;
      const networks = found === undefined ? null : nearby(found);
      if (found !== undefined && networks === null) return null;
      if (error !== null && typeof error !== 'string') return null;
      return {
        type: 'result',
        id,
        error,
        cells: cells ?? null,
        levels: (levels as unknown[] | undefined) ?? null,
        changed: (changed as unknown[] | undefined) ?? null,
        networks,
        told,
      };
    }
    default:
      return typeof m.type === 'string' ? { type: 'unknown', name: m.type } : null;
  }
}

/** A `[major, minor]` version as the room unit and the tool show it. */
export function showVersion([major, minor]: [number, number]): string {
  return `${major}.${minor}`;
}
