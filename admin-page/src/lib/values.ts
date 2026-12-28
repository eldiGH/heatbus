// The settings as a backup file writes them, in the words of the `heatbus` tool (its `setting.rs`): `21.5 °C`,
// `1h30m`, `on`, `+01:00`, each under a friendly name. The page holds a value as the feed has it, a number in its
// unit or an enum's name; here it becomes the file's text and back. What a value may be, its range or its enum's names,
// is not repeated here: the root checks it before a restore changes anything (`lib/restore.ts`).

/** A setting's value as the feed has it. */
export type Value = number | string;
/** Settings by their names in the feed's messages. */
export type Values = Readonly<Record<string, Value>>;

/** How a setting reads in a file. */
type Shape =
  | 'temperature'
  | 'bound'
  | 'difference'
  | 'duration'
  | 'switch'
  | 'choice'
  | 'offset'
  | 'clock'
  | 'minutes'
  | 'rule'
  | 'metres'
  | 'percent'
  | Added;

/** What is added to a sensor's readings, by the unit a file has it in. */
type Added = '+°C' | '+%' | '+ppm' | '+hPa';

/** How each of those is written: with how many digits after the point, and how many of the feed's units make one. */
const ADDED: Readonly<Record<Added, { digits: number; scale: number }>> = {
  '+°C': { digits: 2, scale: 1 },
  '+%': { digits: 2, scale: 1 },
  '+ppm': { digits: 0, scale: 1 },
  '+hPa': { digits: 2, scale: 100 },
};

/** A setting in a file. */
export interface Setting {
  /** Its name there. */
  key: string;
  /** Its register's name, which a file may give it too. */
  register: string;
  /** Its name in the feed's messages. */
  member: string;
  shape: Shape;
}

/** What is wrong with a file, in words for the page. */
export class Fault extends Error {}

/** A zone's settings (`setting::ZONE`). */
export const ZONE: readonly Setting[] = [
  { key: 'min', register: 'setpoint_min', member: 'min', shape: 'temperature' },
  { key: 'max', register: 'setpoint_max', member: 'max', shape: 'temperature' },
  { key: 'hold', register: 'override_duration', member: 'wall_hold', shape: 'duration' },
  { key: 'wall-min', register: 'wall_min', member: 'wall_min', shape: 'bound' },
  { key: 'wall-max', register: 'wall_max', member: 'wall_max', shape: 'bound' },
  { key: 'guard', register: 'condensation_guard', member: 'guard', shape: 'switch' },
  { key: 'margin', register: 'condensation_margin', member: 'guard_margin', shape: 'difference' },
  { key: 'setpoint', register: 'normal_setpoint', member: 'normal', shape: 'temperature' },
  { key: 'guard-max', register: 'condensation_max', member: 'guard_max', shape: 'temperature' },
  { key: 'control', register: 'zone_control', member: 'control', shape: 'choice' },
  { key: 'share', register: 'zone_duty', member: 'share', shape: 'percent' },
];

/** The house's (`setting::HOUSE`). */
export const HOUSE: readonly Setting[] = [
  { key: 'language', register: 'language', member: 'language', shape: 'choice' },
  { key: 'clock', register: 'clock_show', member: 'clock_show', shape: 'choice' },
  { key: 'time', register: 'time_format', member: 'time_format', shape: 'choice' },
  { key: 'date', register: 'date_format', member: 'date_format', shape: 'choice' },
  { key: 'accent', register: 'accent', member: 'accent', shape: 'choice' },
  { key: 'utc-offset', register: 'tz_offset', member: 'tz_offset', shape: 'offset' },
  { key: 'summer-adds', register: 'dst_save', member: 'dst_save', shape: 'minutes' },
  { key: 'summer-from', register: 'dst_start', member: 'dst_start', shape: 'rule' },
  { key: 'summer-from-time', register: 'dst_start_time', member: 'dst_start_time', shape: 'clock' },
  { key: 'summer-to', register: 'dst_end', member: 'dst_end', shape: 'rule' },
  { key: 'summer-to-time', register: 'dst_end_time', member: 'dst_end_time', shape: 'clock' },
  { key: 'actuators', register: 'actuator_type', member: 'actuator_type', shape: 'choice' },
];

/** What a room unit adds to its sensors' readings, its own (`setting::UNIT`). */
export const UNIT = [
  { key: 'temperature', register: 'cal_temp_offset', member: 'cal_temp', shape: '+°C' },
  { key: 'humidity', register: 'cal_rh_offset', member: 'cal_rh', shape: '+%' },
  { key: 'co2', register: 'cal_co2_offset', member: 'cal_co2', shape: '+ppm' },
  { key: 'pressure', register: 'cal_pressure_offset', member: 'cal_pressure', shape: '+hPa' },
] as const satisfies readonly Setting[];

/** `n` in two digits. */
function two(n: number): string {
  return String(n).padStart(2, '0');
}

/** Minutes as `06:30`. */
function clock(minutes: number): string {
  return `${two(Math.floor(minutes / 60))}:${two(minutes % 60)}`;
}

/** Seconds as `2h`, `1h30m`, `45s`. */
function duration(s: number): string {
  const parts = [
    [Math.floor(s / 3600), 'h'],
    [Math.floor(s / 60) % 60, 'm'],
    [s % 60, 's'],
  ] as const;
  return parts.flatMap(([n, unit]) => (n > 0 ? [`${n}${unit}`] : [])).join('');
}

/** A length of loops in a file: `42.5 m`. */
export function showMetres(metres: number): string {
  return show('metres', metres);
}

/** `value` as a file has it. */
export function show(shape: Shape, value: Value): string {
  if (typeof value === 'string') return value;
  switch (shape) {
    case 'bound':
      return value === 0 ? 'none' : show('temperature', value);
    case 'temperature':
      return `${value.toFixed(1)} °C`;
    case 'difference':
      return `${value.toFixed(1)} K`;
    case 'metres':
      return `${value.toFixed(1)} m`;
    case 'duration':
      return value === 0 ? 'forever' : duration(value);
    case 'switch':
      return value === 0 ? 'off' : 'on';
    case 'offset':
      return `${value < 0 ? '-' : '+'}${clock(Math.abs(value))}`;
    case 'clock':
      return clock(value);
    case 'minutes':
      return `${value} min`;
    case 'rule':
      return `M${Math.floor(value / 100)}.${Math.floor(value / 10) % 10}.${value % 10}`;
    case 'percent':
      return `${value} %`;
    case '+°C':
    case '+%':
    case '+ppm':
    case '+hPa': {
      const { digits, scale } = ADDED[shape];
      return `${(value / scale).toFixed(digits)} ${shape.slice(1)}`;
    }
    case 'choice':
      return String(value);
  }
}

/** `text` as a number of tenths at most; `null` where it is none. */
function tenths(text: string): number | null {
  return /^-?\d+([.,]\d)?$/.test(text) ? Number(text.replace(',', '.')) : null;
}

/** `text`, as `show` writes it for `shape`, or without the unit; `null` where it is none. */
function added(shape: Added, text: string): number | null {
  const { digits, scale } = ADDED[shape];
  const unit = shape.slice(1);
  const plain = (text.endsWith(unit) ? text.slice(0, -unit.length) : text).trim().replace(',', '.').replace('−', '-');
  const [, whole, rest = ''] = /^([+-]?\d+)(?:\.(\d+))?$/.exec(plain) ?? [];
  if (whole === undefined || rest.length > digits) return null;
  const value = scale === 1 ? Number(plain) : Math.round(Number(plain) * scale);
  return value === 0 ? 0 : value;
}

/** `06:30` in minutes; `null` where it is no time. */
function minutes(text: string): number | null {
  const [, h, m] = /^(\d{1,2}):(\d{1,2})$/.exec(text) ?? [];
  if (h === undefined || m === undefined || Number(h) > 23 || Number(m) > 59) return null;
  return Number(h) * 60 + Number(m);
}

/** `2h`, `1h30m`, `90m` or plain seconds, in seconds; `null` where it is none. */
function seconds(text: string): number | null {
  if (/^\d+$/.test(text)) return Number(text);
  if (!/^(\d+[hms])+$/.test(text)) return null;
  const units: Readonly<Record<string, number>> = { h: 3600, m: 60, s: 1 };
  return [...text.matchAll(/(\d+)([hms])/g)].reduce(
    (sum, [, n, unit]) => sum + Number(n) * (units[unit ?? ''] ?? 0),
    0,
  );
}

/** What `text` has to be, for a reader. */
const FORMS: Readonly<Record<Shape, string>> = {
  temperature: 'a temperature like 21.5 °C',
  bound: 'a temperature like 21.5 °C, or none',
  difference: 'a difference like 5.0 K',
  metres: 'a length like 42.5 m',
  percent: 'a share like 30 %',
  '+°C': 'an offset like -0.35 °C',
  '+%': 'an offset like 1.50 %',
  '+ppm': 'an offset like -40 ppm',
  '+hPa': 'an offset like 0.50 hPa',
  duration: 'a length like 1h30m, or forever',
  switch: 'on or off',
  choice: 'a name',
  offset: 'an offset like +01:00',
  clock: 'a time like 02:00',
  minutes: 'minutes like 60 min',
  rule: 'a day like M3.5.0, the month, the week and the weekday',
};

/** The value `text` means in `shape`; `null` where it is none. */
function parse(shape: Shape, text: string): Value | null {
  switch (shape) {
    case 'bound':
      return text === 'none' ? 0 : parse('temperature', text);
    case 'temperature':
    case 'difference':
      return tenths(text.replace(/[CK° ]+$/, ''));
    case 'metres':
      return tenths(text.replace(/[m ]+$/, ''));
    case 'percent': {
      const n = text.replace(/[% ]+$/, '');
      return /^\d+$/.test(n) ? Number(n) : null;
    }
    case '+°C':
    case '+%':
    case '+ppm':
    case '+hPa':
      return added(shape, text);
    case 'duration': {
      if (text === 'forever' || text === 'for good' || text === '0') return 0;
      const s = seconds(text);
      return s !== null && s > 0 && s < 65_535 ? s : null;
    }
    case 'switch':
      if (['on', 'yes', 'true', '1'].includes(text)) return 1;
      return ['off', 'no', 'false', '0'].includes(text) ? 0 : null;
    case 'choice': {
      const name = text.replace(/[- ]/g, '_');
      return /^[a-z0-9_]+$/.test(name) ? name : null;
    }
    case 'offset': {
      const m = minutes(text.replace(/^[+-]/, ''));
      return m !== null && m !== 0 && text.startsWith('-') ? -m : m;
    }
    case 'clock':
      return minutes(text);
    case 'minutes': {
      const n = text.replace(/ *min$/, '');
      return /^\d+$/.test(n) ? Number(n) : null;
    }
    case 'rule': {
      const [, month = 0, week = 0, day = 0] = (/^M?(\d{1,2})\.(\d)\.(\d)$/.exec(text) ?? []).map(Number);
      const sound = month >= 1 && month <= 12 && week >= 1 && week <= 5 && day <= 6;
      return sound ? month * 100 + week * 10 + day : null;
    }
  }
}

/** The value `text` means in `shape`; a `Fault` naming `what` where it is none. */
export function read(shape: Shape, what: string, text: string): Value {
  const value = parse(shape, text.trim());
  if (value === null) throw new Fault(`${what}: “${text}” is not ${FORMS[shape]}.`);
  return value;
}

/** The length of loops `text` means, m. */
export function readMetres(what: string, text: string): number {
  return Number(read('metres', what, text));
}

/** What `values` has of `settings`, as a file writes them: by name, in the names' order. */
export function showAll(settings: readonly Setting[], values: Values): [key: string, text: string][] {
  const shown = settings.flatMap(({ key, member, shape }): [string, string][] => {
    const value = values[member];
    return value === undefined ? [] : [[key, show(shape, value)]];
  });
  return shown.sort(([a], [b]) => (a < b ? -1 : 1));
}

/**
 * The values of `texts`, a file's settings of `what`: one it does not know, or given twice, is a `Fault`. `default`
 * is one not set.
 */
export function readAll(settings: readonly Setting[], what: string, texts: ReadonlyMap<string, string>): Values {
  const values: Record<string, Value> = {};
  const seen = new Set<string>();
  for (const [key, text] of texts) {
    const setting = settings.find((s) => s.key === key || s.register === key);
    if (!setting) throw new Fault(`${what}: there is no setting “${key}”.`);
    if (seen.has(setting.key)) throw new Fault(`${what}: ${setting.key} is given twice.`);
    seen.add(setting.key);
    if (text.trim() !== 'default') values[setting.member] = read(setting.shape, `${what}: ${key}`, text);
  }
  return values;
}
