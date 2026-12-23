// The house's wiring as Devices shows it (docs/notes/admin-page.md, "Rooms and devices"): each
// coordinator with its ports in their order, what is on each, and the coordinators below it under their ports.
import { health } from './attention.ts';
import { portsOf } from './board.ts';
import { openWords } from './channels.ts';
import { deviceName, zoneName } from './format.ts';
import type { Device } from './messages.ts';
import { type Route } from './route.ts';
import { type House, parent, zoneOf } from './tree.ts';

/** What the line of a room unit in no room says. */
export const NO_ROOM = 'In no room yet';

/** What a port is, for how it is drawn. */
export type PortKind =
  /** A device the root holds. */
  | 'device'
  /** The line to its parent. */
  | 'up'
  /** Its actuators' output. */
  | 'out'
  /** Set up for a device, or a room's unit is expected there, and none is held. */
  | 'missing'
  /** Nothing connected, and nothing expected. */
  | 'free';

/** One port of a coordinator. */
export interface PortNode {
  port: number;
  kind: PortKind;
  /** The device on it; none for the line to a parent. */
  device: Device | undefined;
  name: string;
  /** Whose it is, said beside its name: a unit's room, or that it is in none; what a port with nothing on it waits for. */
  of: string | null;
  /** What more its line says of it. */
  note: string | null;
  /** A room unit in no room: nothing heats by it. */
  loose: boolean;
  /** Where its line leads; `null` where to nowhere. */
  to: Route | null;
  /** The coordinator on it, with its own ports. */
  board: BoardNode | null;
}

/** A coordinator with its ports. */
export interface BoardNode {
  device: Device;
  name: string;
  /** How many of its channels are open, in words. */
  manifold: string | null;
  ports: PortNode[];
}

/** The coordinator at `path` with everything below it; `null` where the root does not hold it. */
function board(house: House, path: string): BoardNode | null {
  const device = house.devices.get(path);
  if (!device) return null;
  const above = parent(path);
  const ports = portsOf(house, path).map(({ port, device: on, name, sub, mode }): PortNode => {
    const zone = zoneOf(house.zones, path === 'root' ? String(port) : `${path}-${port}`);
    const quiet = { port, device: undefined, of: null, note: null, loose: false, to: null, board: null };
    if (on) {
      if (on.path === above) return { ...quiet, kind: 'up', name: `To ${name.toLowerCase()}` };
      return {
        port,
        kind: 'device',
        device: on,
        name: deviceName(on, undefined),
        of: on.kind === 'room_unit' ? (zone ? zoneName(zone) : NO_ROOM) : null,
        note: null,
        loose: on.kind === 'room_unit' && !zone,
        to: { view: 'device', path: on.path },
        board: on.kind === 'coordinator' ? board(house, on.path) : null,
      };
    }
    if (zone || mode === 'room_unit' || mode === 'uplink_master') {
      if (!zone) return { ...quiet, kind: 'missing', name, of: sub };
      const of = `${zoneName(zone)}’s room unit is expected here`;
      return { ...quiet, kind: 'missing', name: 'Nothing answers', of, to: { view: 'room', zone: zone.zone } };
    }
    if (mode === 'actuator_out') return { ...quiet, kind: 'out', name };
    // A line to a parent with none on it: the root's.
    return { ...quiet, kind: 'free', name: mode === 'uplink_slave' ? 'For a parent' : 'Free' };
  });
  return {
    device,
    name: deviceName(device, undefined),
    manifold: device.channels ? openWords(device.channels) : null,
    ports,
  };
}

/** The house's wiring from the root down; `null` before the root told of itself. */
export function infra(house: House): BoardNode | null {
  return board(house, 'root');
}

/** How many devices are below `board`, and how many of them, or of the ports that miss one, are not well. */
export function below(board: BoardNode): { devices: number; unwell: number } {
  let [devices, unwell] = [0, 0];
  for (const port of board.ports) {
    if (port.device) devices += 1;
    if (port.kind === 'missing' || (port.device && health(port.device) !== 'ok')) unwell += 1;
    if (port.board) {
      const under = below(port.board);
      devices += under.devices;
      unwell += under.unwell;
    }
  }
  return { devices, unwell };
}

/** Whether `board` or one below it has a port with nothing on it. */
export function hasFree(board: BoardNode): boolean {
  return board.ports.some((port) => port.kind === 'free' || (port.board !== null && hasFree(port.board)));
}

/** `ports` with each run of free ones as one entry, where `folded`. */
export function runs(ports: readonly PortNode[], folded: boolean): (PortNode | { free: number[] })[] {
  const out: (PortNode | { free: number[] })[] = [];
  for (const port of ports) {
    const last = out.at(-1);
    if (!folded || port.kind !== 'free') out.push(port);
    else if (last && 'free' in last) last.free.push(port.port);
    else out.push({ free: [port.port] });
  }
  return out;
}

/** "Port 3 free", "Ports 6–8 free". */
export function freeWords(free: readonly number[]): string {
  const [first, last] = [free[0], free.at(-1)];
  return free.length === 1 ? `Port ${first} free` : `Ports ${first}–${last} free`;
}

/** A line's key among its coordinator's: its port, or the first of a run of free ones. */
export function keyOf(entry: PortNode | { free: number[] }): string {
  return 'free' in entry ? `free${entry.free[0]}` : String(entry.port);
}

/** Where a line of the tree stands among all that show, from the top, and how many lines it and what hangs under it
 * take. */
export interface Place {
  at: number;
  lines: number;
}

/**
 * Each line's place, by its coordinator's path and its key (`path/key`), with the free ports `folded` or not and the
 * coordinators in `collapsed` showing none of theirs: the tree's lines are drawn in that order.
 */
export function placesOf(
  board: BoardNode,
  folded: boolean,
  collapsed: ReadonlySet<string>,
  places = new Map<string, Place>(),
): Map<string, Place> {
  for (const entry of runs(board.ports, folded)) {
    const place = { at: places.size, lines: 1 };
    places.set(`${board.device.path}/${keyOf(entry)}`, place);
    if (!('free' in entry) && entry.board && !collapsed.has(entry.board.device.path)) {
      placesOf(entry.board, folded, collapsed, places);
    }
    place.lines = places.size - place.at;
  }
  return places;
}
