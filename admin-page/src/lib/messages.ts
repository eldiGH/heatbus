// The live feed's messages, as the root sends them (`heatbus_node::admin::feed`):
// JSON objects, each with a `type`. A type this page does not know is kept as
// `unknown`, so a newer root does not break an older page.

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

/** A message of a type this page does not know. */
export interface Unknown {
  type: 'unknown';
  /** The type it gave. */
  name: string;
}

/** A message from the root. */
export type Message = Hello | Clock | Unknown;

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
    default:
      return typeof m.type === 'string' ? { type: 'unknown', name: m.type } : null;
  }
}

/** A `[major, minor]` version as the room unit and the tool show it. */
export function showVersion([major, minor]: [number, number]): string {
  return `${major}.${minor}`;
}
