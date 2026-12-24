// What each of a coordinator's ports does (§4.2), as its page edits it. That is the board's own, as the least length its
// manifold keeps open is (`lib/manifold.ts`): the root passes a change down to it, and the feed's `board` message tells
// it once the board has it (`heatbus_node::board`).

import { HEALTH_WORDS, health } from './attention.ts';
import type { Outcome } from './control.ts';
import { degrees, deviceName, heating, zoneName } from './format.ts';
import type { Board, Device, Offsets, PortMode, Zone } from './messages.ts';
import { nameBytes, nameFault } from './name.ts';
import { type Choice, has } from './place.ts';
import { type House, below, hops, parent, zoneOf } from './tree.ts';

/** A port's field in the form, and in the message. */
type PortField = `port_${number}`;

/** Every port's mode, by its field. */
export type BoardForm = Record<PortField, PortMode | null>;

/** The message that sets some of them; with a room unit's `path`, some of its calibration offsets (`lib/unit.ts`). */
export interface BoardSettings extends Partial<Offsets> {
  type: 'board_settings';
  path: string;
  /** `default` takes it back to none set, as a restore does (`lib/restore.ts`). */
  min_open?: number | 'default';
  /** What the coordinator is called: its name's bytes in base64 (`lib/name.ts`), all 0 for none. */
  name?: string;
  [port: PortField]: PortMode;
}

/** Port `port`'s field, ports counted from 1. */
export function field(port: number): PortField {
  return `port_${port}`;
}

/** The form of `board` as the root tells it. */
export function boardForm({ ports }: Board): BoardForm {
  const form: BoardForm = {};
  for (const [i, mode] of ports.entries()) form[field(i + 1)] = mode;
  return form;
}

/** The message that sets the fields of `change` on the coordinator at `path`. */
export function boardSettings(path: string, change: Partial<BoardForm>): BoardSettings {
  const settings: BoardSettings = { type: 'board_settings', path };
  for (const [key, mode] of Object.entries(change)) {
    if (mode) settings[key as PortField] = mode;
  }
  return settings;
}

/** The message that calls the coordinator at `path` `name`; an empty one takes its name away. The root keeps it for
 * that place in the tree and passes it down, so the board there need not answer. */
export function boardName(path: string, name: string): BoardSettings {
  return { type: 'board_settings', path, name: btoa(String.fromCharCode(...nameBytes(name))) };
}

/** What `typed` comes to for a coordinator called `name`: why the root would not take it, and whether it is another. */
export function naming(name: string | null, typed: string): { fault: string | null; changed: boolean } {
  return { fault: nameFault(typed), changed: typed.trim() !== (name ?? '') };
}

/** Whether the root tells the name last `saved` from a coordinator's field, none where nothing was: only then does
 * the field show the root's `name` again in place of what was typed. */
export function nameTold(saved: string | null, name: string | null): boolean {
  return saved !== null && saved === (name ?? '');
}

/** What each mode says of its port. */
const MODES: Readonly<Record<PortMode, string>> = {
  unconfigured: 'Not set',
  room_unit: 'Room unit',
  uplink_master: 'Coordinator',
  uplink_slave: 'Its parent',
  actuator_out: 'Actuators',
};

/** Whether `board`'s port `port` is the line to its parent: what it does cannot be changed from there. */
export function isUplink(board: Board, port: number): boolean {
  return board.uplink === port;
}

/** What `board`'s port `port` can be set to, `chosen` among them. While another port answers its parent, none else
 * can be made to: the board refuses it. `answers` says whether a device answers on it: below the root such a port is
 * found again the moment it is not set (§4.9), so that is no choice there. */
export function modeChoices(board: Board, port: number, chosen: PortMode | null, answers: boolean): Choice[] {
  const able = (mode: PortMode) => {
    if (mode === chosen) return true;
    if (mode === 'unconfigured') return !answers || board.path === 'root';
    if (mode === 'uplink_slave' && board.uplink !== null && board.uplink !== port) return false;
    return has(board.takes[mode], port - 1);
  };
  const modes = (Object.keys(MODES) as PortMode[]).filter(able);
  const choices = modes.map((mode): Choice => [mode, MODES[mode]]);
  return chosen === null ? [['', 'Not known'], ...choices] : choices;
}

/** The mode a select's `value` stands for; `null` for none. */
export function modeOf(value: string): PortMode | null {
  return Object.hasOwn(MODES, value) ? (value as PortMode) : null;
}

/** The device on port `port` of the coordinator at `path`, if the root holds one. */
export function onPort(house: House, path: string, port: number): Device | undefined {
  return below(house.devices, path).find((device) => hops(device.path)?.at(-1) === port);
}

/** One port of a coordinator, as its page lists it. */
export interface PortRow {
  port: number;
  /** The device on it, if the root holds one; its parent on the line it is reached by. */
  device: Device | undefined;
  /** What is on it, and what more there is to say of that. */
  name: string;
  sub: string | null;
  /** What the port is set to, the line to its parent as such; `null` where the coordinator does not tell its ports. */
  mode: PortMode | null;
}

/** What is on port `port`, `device` and the room whose unit is there, else what the port is set to. */
function portWords(device: Device | undefined, zone: Zone | undefined, mode: PortMode | null): [string, string | null] {
  if (device) {
    const name = deviceName(device, zone);
    if (device.stale || device.kind === 'coordinator') return [name, HEALTH_WORDS[health(device)]];
    if (!zone) return [name, 'In no room yet: choose its room'];
    const heats = zone.target === null ? '' : `, ${heating(zone) ? 'heating' : 'idle'}, to ${degrees(zone.target)}`;
    return [name, `Room unit${heats}`];
  }
  if (zone) return [zoneName(zone), 'Its room unit is not found here'];
  switch (mode) {
    case 'uplink_slave':
      return ['A line to a parent', null];
    case 'actuator_out':
      return ['Actuators', null];
    case 'room_unit':
      return ['Nothing answers', 'Set up for a room unit'];
    case 'uplink_master':
      return ['Nothing answers', 'Set up for a coordinator'];
    case 'unconfigured':
    case null:
      return ['Nothing found', null];
  }
}

/** Every port of the coordinator at `path`, port 1 first; only those with a device where it does not tell its ports. */
export function portsOf(house: House, path: string): PortRow[] {
  const board = house.boards.get(path);
  const above = parent(path);
  const row = (port: number, mode: PortMode | null): PortRow => {
    const up = mode === 'uplink_slave' && above !== null ? house.devices.get(above) : undefined;
    if (up) {
      return { port, device: up, name: deviceName(up, undefined), sub: 'Its parent: the line it is reached by', mode };
    }
    const zone = zoneOf(house.zones, path === 'root' ? String(port) : `${path}-${port}`);
    const device = onPort(house, path, port);
    const [name, sub] = portWords(device, zone, mode);
    return { port, device, name, sub, mode };
  };
  if (!board || board.ports.length === 0) {
    return below(house.devices, path).map((device) => row(hops(device.path)?.at(-1) ?? 0, null));
  }
  return board.ports.map((mode, i) => row(i + 1, isUplink(board, i + 1) ? 'uplink_slave' : mode));
}

/** A device's name within a sentence. */
function named(device: Device, zone: Zone | undefined): string {
  if (zone) return `${zoneName(zone)}’s room unit`;
  return device.name ?? `the ${deviceName(device, undefined).toLowerCase()}`;
}

/** What saving `form` cuts off, a sentence each: a device on a port set to something else. A port not set finds its
 * device again by itself where the coordinator has a parent (§4.9); the root's does not. */
export function cutOff(house: House, board: Board, form: BoardForm): string[] {
  return board.ports.flatMap((mode, i) => {
    const port = i + 1;
    const chosen = form[field(port)];
    const device = onPort(house, board.path, port);
    if (!device || chosen === mode || chosen === undefined) return [];
    const needs: PortMode = device.kind === 'room_unit' ? 'room_unit' : 'uplink_master';
    if (chosen === needs || (chosen === 'unconfigured' && board.path !== 'root')) return [];
    const all = device.kind === 'coordinator' ? ', and everything below it' : '';
    return [`Port ${port} loses ${named(device, zoneOf(house.zones, device.path))}${all}.`];
  });
}

/** How long a change taken by the root waits to be seen on the board, ms: a coordinator three levels down is read
 * again within a sweep of each above it. */
export const HELD_MS = 40_000;

/** What `Holds` does in the world. */
export interface HoldsEffects {
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** Whether a board shows what was asked of it: "Saved" is said only once it does, as it may still refuse what the
 * root passed on, or go silent before it has it. */
export class Holds<T extends object> {
  readonly #effects: HoldsEffects;
  #form: T | null = null;
  #waiting: { change: Partial<T>; end: (held: boolean) => void } | null = null;

  constructor(effects: HoldsEffects) {
    this.#effects = effects;
  }

  /** The feed tells the form as it is held. */
  feed(form: T): void {
    this.#form = form;
    if (this.#waiting && this.#has(this.#waiting.change)) this.#waiting.end(true);
  }

  /** `outcome` of asking for `change`, once the board shows it; a refusal of `not_seen` where it does not in time. */
  async seen(change: Partial<T>, outcome: Outcome): Promise<Outcome> {
    if (outcome.kind !== 'done' || this.#has(change)) return outcome;
    this.#waiting?.end(false);
    const held = await new Promise<boolean>((resolve) => {
      const end = (held: boolean) => {
        cancel();
        this.#waiting = null;
        resolve(held);
      };
      const cancel = this.#effects.after(HELD_MS, () => {
        end(false);
      });
      this.#waiting = { change, end };
    });
    return held ? outcome : { kind: 'refused', reason: 'not_seen' };
  }

  #has(change: Partial<T>): boolean {
    const form = this.#form;
    return form !== null && (Object.keys(change) as (keyof T)[]).every((key) => form[key] === change[key]);
  }
}
