// The root's MQTT broker, in the settings (`heatbus_node::admin::feed`, `mqtt`): the form it is edited as, the message
// that sets it, how the link to it stands, and the owner's own root certificate, read from a file. The root never
// tells the password, only that there is one.

import { base64 } from './base64.ts';
import type { Mqtt } from './messages.ts';

/** What the root takes at most: the broker's name, the user and the password, and the topics' prefix, in bytes. */
const TEXT_BYTES = 64;
const PREFIX_BYTES = 32;
/** The largest certificate it takes, in bytes (`network::ca::CA_BYTES`). */
export const CA_BYTES = 1024;
/** The highest port: 65535 is the register's "not available". */
const PORT_MAX = 65_534;
/** The prefix where none is set. */
export const DEFAULT_PREFIX = 'heatbus';

/** The broker's settings as they are edited. */
export interface MqttForm {
  /** Empty for none: MQTT is off. */
  host: string;
  /** Empty for MQTT's own. */
  port: string;
  tls: boolean;
  check: boolean;
  /** Whether the root takes commands from the broker. */
  commands: boolean;
  user: string;
  /** The next password, empty for none; `null` leaves the root's as it is. */
  password: string | null;
  prefix: string;
}

/** The message that sets some of the broker's settings: its texts in base64, `port` `null` for MQTT's own. */
export interface MqttSettings {
  type: 'mqtt_settings';
  host?: string;
  port?: number | null;
  /** `null` for the root's default. */
  tls?: boolean | null;
  check?: boolean | null;
  commands?: boolean | null;
  user?: string;
  password?: string;
  prefix?: string;
}

/** The form as the root tells it. */
export function mqttForm({ host, port, tls, check, commands, user, prefix }: Mqtt): MqttForm {
  return {
    host: host ?? '',
    port: port?.toString() ?? '',
    tls,
    check,
    commands,
    user: user ?? '',
    password: null,
    prefix,
  };
}

/** The form as the root holds it once it took it. */
export function takenMqtt(form: MqttForm): MqttForm {
  const port = form.port.trim();
  return {
    ...form,
    host: form.host.trim(),
    port: port === '' ? '' : String(Number(port)),
    prefix: form.prefix.trim() || DEFAULT_PREFIX,
  };
}

/** The message for what `change` has of the form, as `takenMqtt` leaves it. */
export function mqttSettings({ host, port, user, password, prefix, ...switches }: Partial<MqttForm>): MqttSettings {
  return {
    type: 'mqtt_settings',
    ...switches,
    ...(host === undefined ? {} : { host: base64(host) }),
    ...(port === undefined ? {} : { port: port === '' ? null : Number(port) }),
    ...(user === undefined ? {} : { user: base64(user) }),
    ...(password === undefined || password === null ? {} : { password: base64(password) }),
    // The default is set as none, so that it is not kept as the owner's choice.
    ...(prefix === undefined ? {} : { prefix: base64(prefix === DEFAULT_PREFIX ? '' : prefix) }),
  };
}

/** The port that is taken where none is set. */
export function defaultPort(tls: boolean): number {
  return tls ? 8883 : 1883;
}

/** Why `text` is none the root takes in a text of `bytes`; `null` where it is one. */
function textError(text: string, bytes: number): string | null {
  if (/\p{Cc}/u.test(text)) return 'It holds a character that cannot be typed, such as a tab.';
  return new TextEncoder().encode(text).length > bytes
    ? `Too long: at most ${bytes} characters, fewer with accented ones.`
    : null;
}

/** What is wrong with each field of the form, `null` for nothing. */
export function mqttErrors(form: MqttForm): Record<'host' | 'port' | 'user' | 'password' | 'prefix', string | null> {
  const [host, port, prefix] = [form.host.trim(), form.port.trim(), form.prefix.trim()];
  return {
    host: /^[\x21-\x7e]*$/.test(host)
      ? /[/:@]/.test(host)
        ? 'Only a host name or an IPv4 address: the port has its own field.'
        : textError(host, TEXT_BYTES)
      : 'A host name or an address, without spaces.',
    port:
      port === '' || (/^\d{1,5}$/.test(port) && Number(port) >= 1 && Number(port) <= PORT_MAX)
        ? null
        : `A number from 1 to ${PORT_MAX}.`,
    user: textError(form.user, TEXT_BYTES),
    password: textError(form.password ?? '', TEXT_BYTES),
    prefix:
      /^[\x21-\x7e]*$/.test(prefix) && !/[+#]|^\/|\/$/.test(prefix)
        ? textError(prefix, PREFIX_BYTES)
        : 'Letters without accents, digits and signs, but no space, + or #, and no / at either end.',
  };
}

/** How the link stands, in a word or two; `ok` where it is up, `wait` where it is not. */
export function mqttStanding({ state, failed }: Mqtt): { dot: 'ok' | 'wait' | 'off'; words: string } {
  if (state === 'online') return { dot: 'ok', words: 'Connected' };
  if (state === 'off') return { dot: 'off', words: 'Off' };
  if (failed !== null || state !== 'connecting') return { dot: 'wait', words: 'Not connected' };
  return { dot: 'off', words: 'Connecting…' };
}

/** Why the root is not connected to the broker, and what to look at; `null` where nothing is known to be wrong. */
export function mqttWhy({ state, failed, check }: Mqtt): string | null {
  switch (failed) {
    case null:
      return state === 'waiting'
        ? 'It waits for the network, or for the time, which a certificate’s check needs.'
        : null;
    case 'unreachable':
      return 'The broker cannot be reached, or ends the connection. Look at its name and port, whether TLS is right, and that it runs. The coordinator tries again every 10 s.';
    case 'refused':
      return 'The broker refuses the user or the password. The coordinator tries again every minute, and at once after a change here.';
    case 'tls_failed':
      return check
        ? 'The TLS connection failed. The broker needs TLS 1.3 and an ECDSA certificate that is valid now, for the name above, from Let’s Encrypt or under your own root certificate. The coordinator tries again every minute, and at once after a change here.'
        : 'The TLS connection failed. The broker needs TLS 1.3 and an ECDSA certificate. The coordinator tries again every minute, and at once after a change here.';
    default:
      return 'The connection failed.';
  }
}

/** What the rooms' overview says of a broker that is set and not reached; `null` where nothing is wrong. */
export function mqttTrouble({ failed }: Mqtt): string | null {
  switch (failed) {
    case null:
      return null;
    case 'refused':
      return 'The broker refuses the user or the password. Heating goes on without it';
    case 'tls_failed':
      return 'No TLS connection to the broker. Heating goes on without it';
    default:
      return 'The broker cannot be reached. Heating goes on without it';
  }
}

/** An EC public key's algorithm, id-ecPublicKey, in DER: the root checks no chain under another key. */
const EC_PUBLIC_KEY = [0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];

/** The length of the DER SEQUENCE that `der` starts with, its header included; `null` for anything else. */
function sequence(der: Uint8Array): number | null {
  const [tag, n = 0, high = 0, low = 0] = der;
  if (tag !== 0x30) return null;
  if (n < 0x80) return 2 + n;
  if (n === 0x81) return 3 + high;
  return n === 0x82 ? 4 + high * 256 + low : null;
}

/** The root certificate in a file's bytes, PEM or DER, or why the root would not take it. */
export function certificate(file: Uint8Array): { der: Uint8Array } | { error: string } {
  const no = { error: 'This file holds no certificate.' };
  let der = file;
  if (file[0] !== 0x30) {
    const text = new TextDecoder().decode(file);
    const found = [...text.matchAll(/-----BEGIN CERTIFICATE-----([\sA-Za-z0-9+/=]*)-----END CERTIFICATE-----/g)];
    if (found.length > 1) return { error: 'This file holds several certificates: choose one with the root alone.' };
    try {
      der = Uint8Array.from(atob(found[0]?.[1] ?? ''), (c) => c.charCodeAt(0));
    } catch {
      return no;
    }
  }
  if (sequence(der) !== der.length) return no;
  if (der.length > CA_BYTES) {
    return { error: `This certificate is too large: at most ${CA_BYTES} bytes, which an ECDSA one keeps to.` };
  }
  const ec = der.some((_, i) => EC_PUBLIC_KEY.every((byte, j) => der[i + j] === byte));
  return ec ? { der } : { error: 'This certificate’s key is not ECDSA, the only kind the coordinator can check.' };
}

/** The message that has the root trust `der` too; none takes the owner's root out. */
export function caCommand(der: Uint8Array | null): { type: 'mqtt_ca'; ca: string } {
  return { type: 'mqtt_ca', ca: der === null ? '' : base64(der) };
}
