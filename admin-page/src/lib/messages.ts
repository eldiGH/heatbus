// The live feed's messages, as the root sends them (`heatbus_node::admin::feed`,
// and the tree's in `heatbus_node::admin::watch`): JSON objects, each with a
// `type`. A type this page does not know is kept as `unknown`, so a newer root
// does not break an older page. Each is checked whole: one malformed is dropped.

/** The first message, when the feed opens. */
export interface Hello {
  type: 'hello';
  /** The root's firmware, `[major, minor]`. */
  firmware: [number, number];
  /** The protocol it speaks, `[major, minor]`: not shown, since the firmware fixes it; kept to tell a root of another major. */
  protocol: [number, number];
  /** When this session logged in, in ms since the Unix epoch. */
  login: number;
}

/** The root's clock, once a second. */
export interface Clock {
  type: 'clock';
  /** Its time, in ms since the Unix epoch; `null` while it is not set. */
  utc: number | null;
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
  /** A number that moves whenever its week changes: the week is then read again (`lib/week.ts`). */
  week: number;
  mode: 'auto' | 'manual';
  /** Its manual setpoint, °C. */
  normal: number;
  /** What the unit applies now, °C. */
  setpoint: number | null;
  /** What the loop regulates to, °C: the setpoint, or the condensation guard's floor. */
  target: number | null;
  /** Where the setpoint comes from (`SetpointSource`: `manual`, `schedule`, `hold`, `no_clock`), while regulated. */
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
  stale: boolean;
  /** Its firmware, `major.minor`; `null` before it was read. */
  firmware: string | null;
  /** The names of its error flags raised (`docs/registers.md`). */
  errors: string[];
  /** Its readings, a room unit's; each `null` where it has none. */
  readings: Readings | null;
}

/** A room unit's readings. */
export interface Readings {
  /** °C. */
  temperature: number | null;
  /** %. */
  humidity: number | null;
  /** ppm. */
  co2: number | null;
  /** Pa. */
  pressure: number | null;
  /** lx. */
  lux: number | null;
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
}

/** A message of a type this page does not know. */
export interface Unknown {
  type: 'unknown';
  /** The type it gave. */
  name: string;
}

/** A message from the root. */
export type Message = Hello | Clock | Zone | Device | Gone | Result | Unknown;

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
  const { mode, normal, min, max, week, duty, open, stale, clamped, condensation_capped: capped } = m;
  if (!f.ok) return null;
  if (mode !== 'auto' && mode !== 'manual') return null;
  if (typeof normal !== 'number' || typeof duty !== 'number') return null;
  if (typeof min !== 'number' || typeof max !== 'number') return null;
  if (typeof week !== 'number') return null;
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
    week,
    mode,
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

function device(m: Record<string, unknown>, path: string): Device | null {
  const { kind, stale, errors } = m;
  const f = new Fields(m);
  const firmware = f.string('fw_version');
  if (kind !== 'room_unit' && kind !== 'coordinator') return null;
  if (typeof stale !== 'boolean') return null;
  if (!Array.isArray(errors) || !errors.every((e) => typeof e === 'string')) return null;
  const readings =
    kind === 'room_unit'
      ? {
          temperature: f.number('temperature'),
          humidity: f.number('humidity'),
          co2: f.number('co2'),
          pressure: f.number('pressure'),
          lux: f.number('lux'),
        }
      : null;
  if (!f.ok) return null;
  return { type: 'device', path, kind, stale, firmware, errors, readings };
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
      return firmware && protocol && login !== null ? { type: 'hello', firmware, protocol, login } : null;
    }
    case 'clock': {
      if (m.utc === null) return { type: 'clock', utc: null };
      const utc = time(m.utc);
      return utc === null ? null : { type: 'clock', utc };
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
    case 'result': {
      const { id, error, cells } = m;
      if (typeof id !== 'number' || !Number.isInteger(id)) return null;
      if (cells !== undefined && typeof cells !== 'string') return null;
      return error === null || typeof error === 'string' ? { type: 'result', id, error, cells: cells ?? null } : null;
    }
    default:
      return typeof m.type === 'string' ? { type: 'unknown', name: m.type } : null;
  }
}

/** A `[major, minor]` version as the room unit and the tool show it. */
export function showVersion([major, minor]: [number, number]): string {
  return `${major}.${minor}`;
}
