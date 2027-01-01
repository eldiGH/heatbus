// The house as the feed tells it (`heatbus_node::admin::watch`): the zones in
// use, the devices the root holds, and each zone's temperatures since the page
// opened. The root keeps no history: a graph shows what arrived while the page
// was open, and long history is Home Assistant's (docs/notes/admin-page.md).
//
// A feed sends everything when it opens, then only what changes; what went is
// said once, as `gone`. A feed opened again after a loss has missed those, so
// after its `hello` the page keeps what it showed until the first pass is over,
// at the second clock (one comes before the pass and one after), and then drops
// whatever the pass did not send.

import { type Marks, type Values, marked, unseen } from './fresh.ts';
import type { Layout } from './layout.ts';
import type {
  ActuatorType,
  Board,
  Device,
  Glass,
  Message,
  Away,
  Mqtt,
  Certificate,
  Network,
  Rollout,
  TimeZone,
  Update,
  Zone,
} from './messages.ts';
import { type Transfer, told } from './rate.ts';
import type { SharedWeeks } from './shared.ts';

/** How long a zone's temperatures are kept, ms. */
export const HISTORY_MS = 30 * 60_000;

/** A temperature, and when it came on the page's clock. */
export interface Sample {
  at: number;
  value: number;
}

/** What the feed has told of the house. */
export interface House {
  zones: ReadonlyMap<number, Zone>;
  devices: ReadonlyMap<string, Device>;
  /** Each coordinator's rollout, by its path (`lib/updates.ts`). */
  rollouts: ReadonlyMap<string, Rollout>;
  /** Each coordinator's own settings, by its path (`lib/board.ts`). */
  boards: ReadonlyMap<string, Board>;
  /** Where the root's own update stands; `null` before it was told. */
  update: Update | null;
  /** The rooms' groups, the house's own (`lib/layout.ts`); `null` before they were told. */
  layout: Layout | null;
  /** What every room unit's glass shows, the house's setting; `null` before it was told. */
  glass: Glass | null;
  /** Which way the house's actuators work; `null` before it was told. */
  actuators: ActuatorType | null;
  /** The house's time zone; `null` before it was told. */
  timeZone: TimeZone | null;
  /** The root's Wi-Fi and time server; `null` before they were told. */
  network: Network | null;
  /** The root's MQTT broker; `null` before it was told. */
  mqtt: Mqtt | null;
  certificate: Certificate | null;
  /** Away in every room (`lib/absence.ts`); `null` before it was told. */
  away: Away | null;
  /** The weeks that rooms share (`lib/shared.ts`); `null` before they were told. */
  weeks: SharedWeeks | null;
  /** When each device now trying a release began to, on the page's clock, by its path (`lib/updates.ts`). */
  trials: ReadonlyMap<string, number>;
  /** How fast each device now sent an image gets it (`lib/rate.ts`), by its path. */
  transfers: ReadonlyMap<string, Transfer>;
  /** Each zone's temperatures, oldest first. */
  history: ReadonlyMap<number, readonly Sample[]>;
  /** When each reading last changed (`lib/fresh.ts`): a zone's under its number, a device's under its path. */
  marks: ReadonlyMap<number | string, Marks>;
  /** Since a feed's `hello`, until its first pass is over: what it sent, and the clocks it sent. */
  confirming: { zones: ReadonlySet<number>; devices: ReadonlySet<string>; clocks: number } | null;
}

/** Nothing told yet. */
export const EMPTY: House = {
  zones: new Map(),
  devices: new Map(),
  rollouts: new Map(),
  boards: new Map(),
  update: null,
  layout: null,
  glass: null,
  actuators: null,
  timeZone: null,
  network: null,
  mqtt: null,
  certificate: null,
  away: null,
  weeks: null,
  trials: new Map(),
  transfers: new Map(),
  history: new Map(),
  marks: new Map(),
  confirming: null,
};

/** A zone's readings that are marked. */
function zoneValues(zone: Zone): Values {
  return { current: zone.current, humidity: zone.humidity };
}

/** A device's readings that are marked; none for a coordinator. */
function deviceValues(device: Device): Values {
  return { ...device.readings };
}

/** `map` with `key` set to `value`. */
function set<K, V>(map: ReadonlyMap<K, V>, key: K, value: V): Map<K, V> {
  return new Map(map).set(key, value);
}

/** `map` without `key`. */
function without<K, V>(map: ReadonlyMap<K, V>, key: K): Map<K, V> {
  const next = new Map(map);
  next.delete(key);
  return next;
}

/**
 * `history` with zone `zone`'s temperature added at `at`, where it changed, and what is too old dropped: all but the
 * newest sample before the window, which still holds at its start.
 */
function record(history: House['history'], zone: Zone, at: number): House['history'] {
  if (zone.current === null) return history;
  const samples = history.get(zone.zone) ?? [];
  if (samples.at(-1)?.value === zone.current) return history;
  const inside = samples.findIndex((s) => at - s.at <= HISTORY_MS);
  const from = inside === -1 ? samples.length - 1 : Math.max(inside - 1, 0);
  return set(history, zone.zone, [...samples.slice(from), { at, value: zone.current }]);
}

/** `house` after `message`, which came at `at` on the page's clock. */
export function apply(house: House, message: Message, at: number): House {
  const c = house.confirming;
  switch (message.type) {
    case 'hello':
      return { ...house, confirming: { zones: new Set(), devices: new Set(), clocks: 0 } };
    case 'clock': {
      if (!c) return house;
      if (c.clocks + 1 < 2) return { ...house, confirming: { ...c, clocks: c.clocks + 1 } };
      const zones = new Map([...house.zones].filter(([k]) => c.zones.has(k)));
      const devices = new Map([...house.devices].filter(([p]) => c.devices.has(p)));
      const history = new Map([...house.history].filter(([k]) => zones.has(k)));
      // What a reading did while no feed told of it the page did not see: every mark starts anew.
      const kept = [...house.marks].filter(([key]) => (typeof key === 'number' ? zones.has(key) : devices.has(key)));
      const marks = new Map(kept.map(([key, of]) => [key, unseen(of, at)]));
      // A coordinator's rollout and its settings go with it; the root's own are sent in every pass.
      const rollouts = new Map([...house.rollouts].filter(([p]) => devices.has(p)));
      const boards = new Map([...house.boards].filter(([p]) => devices.has(p)));
      return { ...house, zones, devices, rollouts, boards, history, marks, confirming: null };
    }
    case 'zone': {
      const before = house.zones.get(message.zone);
      const marks = marked(house.marks.get(message.zone), before && zoneValues(before), zoneValues(message), at);
      return {
        ...house,
        zones: set(house.zones, message.zone, message),
        history: record(house.history, message, at),
        marks: set(house.marks, message.zone, marks),
        confirming: c && { ...c, zones: new Set(c.zones).add(message.zone) },
      };
    }
    case 'device': {
      const before = house.devices.get(message.path);
      const marks = marked(house.marks.get(message.path), before && deviceValues(before), deviceValues(message), at);
      return {
        ...house,
        devices: set(house.devices, message.path, message),
        marks: set(house.marks, message.path, marks),
        confirming: c && { ...c, devices: new Set(c.devices).add(message.path) },
      };
    }
    case 'gone':
      if ('zone' in message.what) {
        return {
          ...house,
          zones: without(house.zones, message.what.zone),
          history: without(house.history, message.what.zone),
          marks: without(house.marks, message.what.zone),
        };
      }
      return {
        ...house,
        devices: without(house.devices, message.what.path),
        rollouts: without(house.rollouts, message.what.path),
        boards: without(house.boards, message.what.path),
        marks: without(house.marks, message.what.path),
      };
    case 'rollout': {
      // A device sent the whole image and booted into it tries it from when the page first saw that.
      const trials = new Map(house.trials);
      const transfers = new Map(house.transfers);
      for (const [i, port] of message.ports.entries()) {
        const path = message.path === 'root' ? String(i + 1) : `${message.path}-${i + 1}`;
        if (port?.state !== 'sending' || (port.progress ?? 0) < 100) trials.delete(path);
        else if (!trials.has(path)) trials.set(path, at);
        if (port?.state !== 'sending' || port.progress === null || port.progress >= 100) transfers.delete(path);
        else transfers.set(path, told(transfers.get(path), port.progress, 100, at));
      }
      return { ...house, rollouts: set(house.rollouts, message.path, message), trials, transfers };
    }
    case 'board':
      return { ...house, boards: set(house.boards, message.path, message) };
    case 'update': {
      const transfers =
        message.state === 'receiving'
          ? set(house.transfers, 'root', told(house.transfers.get('root'), message.received, message.size, at))
          : without(house.transfers, 'root');
      // The root says for how long it has tried: the first telling fixes when it began.
      const trying = message.state === 'trial' && message.trial !== null;
      if (trying && house.trials.has('root')) return { ...house, update: message, transfers };
      const trials = trying
        ? set(house.trials, 'root', at - (message.trial ?? 0) * 1000)
        : without(house.trials, 'root');
      return { ...house, update: message, trials, transfers };
    }
    case 'layout':
      return { ...house, layout: message.layout };
    case 'house':
      return { ...house, glass: message.glass, actuators: message.actuators, timeZone: message.timeZone };
    case 'network':
      return { ...house, network: message };
    case 'mqtt':
      return { ...house, mqtt: message };
    case 'certificate':
      return { ...house, certificate: message };
    case 'away':
      return { ...house, away: message };
    case 'weeks':
      return { ...house, weeks: message.weeks };
    case 'result':
    case 'unknown':
      return house;
  }
}

/** A device's path as hops, `[]` for the root's; `null` where it is not a path. */
export function hops(path: string): number[] | null {
  if (path === 'root') return [];
  const parts = path.split('-').map(Number);
  return parts.every((n) => Number.isInteger(n) && n >= 1 && n <= 15) ? parts : null;
}

/** The path of the coordinator a device hangs on, `root` for one on the root's own port; `null` for the root's. */
export function parent(path: string): string | null {
  const h = hops(path);
  if (!h || h.length === 0) return null;
  return h.length === 1 ? 'root' : h.slice(0, -1).join('-');
}

/** A device in the tree's order, with how deep it lies below the root. */
export interface Placed {
  device: Device;
  depth: number;
}

/** The devices in the tree's order: the root, then each port's device followed by those below it. */
export function ordered(devices: ReadonlyMap<string, Device>): Placed[] {
  const placed = [...devices.values()].flatMap((device) => {
    const h = hops(device.path);
    return h ? [{ device, hops: h }] : [];
  });
  placed.sort((a, b) => {
    for (let i = 0; i < Math.min(a.hops.length, b.hops.length); i += 1) {
      const d = (a.hops[i] ?? 0) - (b.hops[i] ?? 0);
      if (d !== 0) return d;
    }
    return a.hops.length - b.hops.length;
  });
  return placed.map(({ device, hops: h }) => ({ device, depth: h.length }));
}

/** The devices on `path`'s own ports, in their ports' order. */
export function below(devices: ReadonlyMap<string, Device>, path: string): Device[] {
  return ordered(devices)
    .map(({ device }) => device)
    .filter((device) => parent(device.path) === path);
}

/** The zones in their order, by number. */
export function zonesInOrder(zones: ReadonlyMap<number, Zone>): Zone[] {
  return [...zones.values()].sort((a, b) => a.zone - b.zone);
}

/** The zone whose unit is at `path`, if any. */
export function zoneOf(zones: ReadonlyMap<number, Zone>, path: string): Zone | undefined {
  return [...zones.values()].find((z) => z.unit === path);
}
