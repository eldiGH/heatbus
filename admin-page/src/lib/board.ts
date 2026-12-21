// A coordinator's own settings (§4.2, §10.6), as its page edits them: what each of its ports does, and the least
// length of loops its manifold keeps open. They are the board's own: the root passes a change down to it, and the
// feed's `board` message tells it once the board has it (`heatbus_node::board`).

import type { Outcome } from './control.ts';
import { deviceName, zoneName } from './format.ts';
import type { Board, Device, PortMode, Zone } from './messages.ts';
import { type Choice, has, metres } from './place.ts';
import { type House, below, hops, zoneOf } from './tree.ts';

/** A port's field in the form, and in the message. */
type PortField = `port_${number}`;

/** A coordinator's own settings, as its form holds them: every port's mode, by its field. */
export interface BoardForm {
  /** The least length of loops kept open, m, as typed; empty or 0 for none. */
  minOpen: string;
  [port: PortField]: PortMode | null;
}

/** The message that sets some of them. */
export interface BoardSettings {
  type: 'board_settings';
  path: string;
  /** `default` takes it back to none set, as a restore does (`lib/restore.ts`). */
  min_open?: number | 'default';
  [port: PortField]: PortMode;
}

/** Port `port`'s field, ports counted from 1. */
export function field(port: number): PortField {
  return `port_${port}`;
}

/** The form of `board` as the root tells it. */
export function boardForm({ ports, minOpen }: Board): BoardForm {
  const form: BoardForm = { minOpen: length(minOpen) };
  for (const [i, mode] of ports.entries()) form[field(i + 1)] = mode;
  return form;
}

/** A length as the form shows it: empty for none. */
function length(metres: number | null): string {
  return metres === null || metres === 0 ? '' : String(metres);
}

/** The form as the board holds it once it took it. */
export function boardTaken(form: BoardForm): BoardForm {
  const typed = metres(form.minOpen);
  return typed === undefined ? form : { ...form, minOpen: length(typed) };
}

/** The message that sets the fields of `change` on the coordinator at `path`. */
export function boardSettings(path: string, change: Partial<BoardForm>): BoardSettings {
  const settings: BoardSettings = { type: 'board_settings', path };
  for (const [key, mode] of Object.entries(change)) {
    if (key !== 'minOpen' && mode) settings[key as PortField] = mode as PortMode;
  }
  const least = change.minOpen === undefined ? undefined : metres(change.minOpen);
  if (least !== undefined) settings.min_open = least ?? 0;
  return settings;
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

/** A device's name within a sentence. */
function named(device: Device, zone: Zone | undefined): string {
  if (zone) return `${zoneName(zone)}’s room unit`;
  return `the ${deviceName(device, undefined).toLowerCase()}`;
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
export class Holds {
  readonly #effects: HoldsEffects;
  #form: BoardForm | null = null;
  #waiting: { change: Partial<BoardForm>; end: (held: boolean) => void } | null = null;

  constructor(effects: HoldsEffects) {
    this.#effects = effects;
  }

  /** The feed tells the form as the board holds it. */
  feed(form: BoardForm): void {
    this.#form = form;
    if (this.#waiting && this.#has(this.#waiting.change)) this.#waiting.end(true);
  }

  /** `outcome` of asking for `change`, once the board shows it; a refusal of `not_seen` where it does not in time. */
  async seen(change: Partial<BoardForm>, outcome: Outcome): Promise<Outcome> {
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

  #has(change: Partial<BoardForm>): boolean {
    const form = this.#form;
    return form !== null && (Object.keys(change) as (keyof BoardForm)[]).every((key) => form[key] === change[key]);
  }
}
