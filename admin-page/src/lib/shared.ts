// The weeks that rooms share (§8.7; `heatbus_node::shared_weeks`): up to eight on the root, each a name and a shape,
// which level applies when. A room that follows one has its shape as its own week, and the levels' temperatures stay
// each room's. The feed's `weeks` message tells them without their shapes, which are read when needed.
//
// The root invents no temperature: a half hour of a level that a room has none for applies Normal there. So this
// page gives a room its missing temperatures as it begins to follow a week, and as a week it follows gets a level
// that it has not (`joined`, `saveShared`).

import type { Command, LevelMember, Outcome } from './control.ts';
import type { Zone } from './messages.ts';
import { base64 } from './base64.ts';
import { nameBytes } from './name.ts';
import {
  CELLS,
  LEVELS,
  NORMAL,
  ROOM_WEEK,
  type Shape,
  type Week,
  WeekEditor,
  type WeekState,
  levelValue,
  levelsInUse,
  newValue,
  weekOf,
  withLevel,
} from './week.ts';

/** The most weeks the root holds for rooms to share. */
export const SHARED_WEEKS = 8;

/** One of them, as the feed tells it. */
export interface SharedWeek {
  readonly name: string;
  /** A number that moves whenever its shape changes. */
  readonly shape: number;
  /** The numbers of the zones that follow it. */
  readonly rooms: readonly number[];
}

/** Every place there is for one, `null` where there is none. */
export type SharedWeeks = readonly (SharedWeek | null)[];

/** A week that rooms share as it is edited: its name and its shape. */
export interface SharedShape extends Shape {
  readonly name: string;
}

/** Ask the root for a command. */
type Ask = (command: Command) => Promise<Outcome>;

/** The weeks of a `weeks` message; `null` where they are not such. */
export function decodeSharedWeeks(value: unknown): SharedWeeks | null {
  if (!Array.isArray(value) || value.length !== SHARED_WEEKS) return null;
  const weeks: (SharedWeek | null)[] = [];
  for (const entry of value as unknown[]) {
    if (entry === null) {
      weeks.push(null);
      continue;
    }
    if (typeof entry !== 'object') return null;
    const { name, shape, rooms } = entry as Record<string, unknown>;
    if (typeof name !== 'string' || typeof shape !== 'number' || !Array.isArray(rooms)) return null;
    if (!rooms.every((zone): zone is number => typeof zone === 'number' && Number.isInteger(zone))) return null;
    weeks.push({ name, shape, rooms });
  }
  return weeks;
}

/** The place of the week that zone `zone` follows; `null` for none. */
export function followed(weeks: SharedWeeks | null, zone: number): number | null {
  const at = weeks?.findIndex((week) => week?.rooms.includes(zone)) ?? -1;
  return at < 0 ? null : at;
}

/** The shape a `read_shared_week` was answered with, under `name`; `null` where the answer held none. */
export function shapeOf(outcome: Outcome & { kind: 'done' }, name: string): SharedShape | null {
  const { cells = '' } = outcome;
  if (cells.length !== CELLS || !/^[0-7]*$/.test(cells)) return null;
  return { name, cells: Array.from(cells, Number) };
}

/** Whether two are the same, a space at a name's end included: one is typed before the next word. */
export function sameShape(a: SharedShape, b: SharedShape): boolean {
  return a.name === b.name && a.cells.join('') === b.cells.join('');
}

/** The levels beside Normal that `shape` has a half hour on, in their order. */
export function levelsOf(shape: Shape): number[] {
  return [...new Set(shape.cells)].filter((level) => level !== NORMAL).sort((a, b) => a - b);
}

/** The message that makes the shared week at `at` `week`. */
export function sharedWeekCommand(at: number, week: SharedShape): Command {
  return { type: 'shared_week', week: at, name: base64(nameBytes(week.name)), cells: week.cells.join('') };
}

/** The message that takes it away: the rooms that follow it keep their week as their own. */
export function noSharedWeek(at: number): Command {
  return { type: 'shared_week', week: at, name: base64(nameBytes('')) };
}

/** The message that has zone `zone` follow the week at `at`, or none, where it keeps its week as its own; and gives
 * it the temperatures of `levels`, `null` to take a level out of use. A level not among them stays as it is. */
export function followCommand(
  zone: number,
  at: number | null,
  levels: ReadonlyMap<number, number | null> = new Map(),
): Command {
  return { type: 'follow', zone, week: at, ...members(levels) };
}

/** The message that sets the temperatures of `levels` in zone `zone`, as `followCommand` does, and leaves it on the
 * week it has: one that has stopped following since this page was told is not put back. */
export function levelsCommand(zone: number, levels: ReadonlyMap<number, number | null>): Command {
  return { type: 'levels', zone, ...members(levels) };
}

/** `levels` as the members of a message. */
function members(levels: ReadonlyMap<number, number | null>): Partial<Record<LevelMember, number | null>> {
  return Object.fromEntries([...levels].map(([level, value]) => [`level_${level}`, value]));
}

/** The levels whose temperature in `to` is another than in `from`. */
export function changedLevels(from: Week, to: Week): Map<number, number | null> {
  const all = Array.from({ length: LEVELS - 1 }, (_, i) => i + 1);
  return new Map(
    all
      .filter((level) => levelValue(from, level) !== levelValue(to, level))
      .map((level) => [level, levelValue(to, level)]),
  );
}

/** A level of a shared week in one room. */
export interface RoomLevel {
  readonly level: number;
  /** °C: what the room has for it, else what this page offers. */
  readonly value: number;
  /** Whether the room has it. */
  readonly had: boolean;
}

/**
 * The levels that `room`, whose own week is `own`, needs for `shape`: at the temperature it has for each, else at
 * two degrees under its Normal, or as far under it as none of the others is (`newValue`).
 */
export function levelsFor(shape: Shape, own: Week, room: Pick<Zone, 'normal' | 'min' | 'max'>): RoomLevel[] {
  const wanted = levelsOf(shape);
  let week: Week = { ...own, levels: own.levels.map((value, i) => (wanted.includes(i + 1) ? value : null)) };
  return wanted.map((level) => {
    const has = levelValue(own, level);
    const value = has ?? newValue(week, room.normal, room.min, room.max);
    week = withLevel(week, level, value);
    return { level, value, had: has !== null };
  });
}

/** The levels of a room whose week is `own` that `shape` does not have: they go as the room begins to follow it. Kept,
 * one would come into force unasked once the shared week has a level of that number. */
export function leaving(shape: Shape, own: Week): { level: number; value: number }[] {
  const wanted = levelsOf(shape);
  return levelsInUse(own).flatMap((level) => {
    const value = levelValue(own, level);
    return wanted.includes(level) || value === null ? [] : [{ level, value }];
  });
}

/** What a room that begins to follow a week is given: `levels`, and every other one it has out of use (`leaving`). */
export function joined(levels: readonly Pick<RoomLevel, 'level' | 'value'>[], own: Week): Map<number, number | null> {
  return new Map<number, number | null>([
    ...levelsInUse(own).map((level) => [level, null] as const),
    ...levels.map(({ level, value }) => [level, value] as const),
  ]);
}

/**
 * Make the shared week at `at` `week`, which `rooms` follow. A room with no temperature for a level of it is given
 * one first, as `levelsFor` offers it, so that none heats to Normal through a night meant to be cooler. Each room's
 * week is read for that just before, and the first ask that is not done ends it.
 */
export async function saveShared(ask: Ask, at: number, week: SharedShape, rooms: readonly Zone[]): Promise<Outcome> {
  if (levelsOf(week).length > 0) {
    for (const room of rooms) {
      const outcome = await ask({ type: 'read_week', zone: room.zone });
      if (outcome.kind !== 'done') return outcome;
      const own = weekOf(outcome);
      if (own === null) return { kind: 'lost' };
      const missing = levelsFor(week, own, room).filter(({ had }) => !had);
      if (missing.length === 0) continue;
      const given = await ask(levelsCommand(room.zone, new Map(missing.map(({ level, value }) => [level, value]))));
      if (given.kind !== 'done') return given;
    }
  }
  return ask(sharedWeekCommand(at, week));
}

/**
 * Set `level`, Normal or another, to `value` °C in each of `rooms`, which follow one week, one after another and
 * within its limits: written to each, and nothing they share after. The first that is not done ends it and is
 * told, with its room.
 */
export async function setInAll(
  ask: Ask,
  level: number,
  value: number,
  rooms: readonly Zone[],
): Promise<{ outcome: Outcome; room: Zone | null }> {
  for (const room of rooms) {
    const { zone } = room;
    const within = Math.min(room.max, Math.max(room.min, value));
    const outcome = await ask(
      level === NORMAL ? { type: 'normal', zone, value: within } : levelsCommand(zone, new Map([[level, within]])),
    );
    if (outcome.kind !== 'done') return { outcome, room };
  }
  return { outcome: { kind: 'done' }, room: null };
}

/** How many rooms, in words. */
export function roomsWords(count: number): string {
  return count === 1 ? '1 room' : `${count} rooms`;
}

/** The weeks of several rooms as the root holds them, read and read again as the feed tells of changes; a Svelte
 * store, `$weeks` being each room's `WeekState` by its zone's number. */
export class RoomWeeks {
  readonly #read: (zone: number) => Promise<Outcome>;
  readonly #rooms = new Map<number, { editor: WeekEditor; drop: () => void }>();
  #states: ReadonlyMap<number, WeekState> = new Map();
  readonly #listeners = new Set<(states: ReadonlyMap<number, WeekState>) => void>();

  /** `read` asks the root for a zone's week. */
  constructor(read: (zone: number) => Promise<Outcome>) {
    this.#read = read;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (states: ReadonlyMap<number, WeekState>) => void): () => void {
    this.#listeners.add(run);
    run(this.#states);
    return () => this.#listeners.delete(run);
  }

  /** What the feed says: the rooms, and whether it is live. */
  feed(rooms: readonly Pick<Zone, 'zone' | 'week'>[], live: boolean): void {
    const there = new Set(rooms.map(({ zone }) => zone));
    for (const [zone, { drop }] of this.#rooms) {
      if (there.has(zone)) continue;
      drop();
      this.#rooms.delete(zone);
      this.#set(new Map([...this.#states].filter(([other]) => other !== zone)));
    }
    for (const { zone, week } of rooms) this.#editor(zone).feed(week, live);
  }

  #editor(zone: number): WeekEditor {
    const before = this.#rooms.get(zone);
    if (before) return before.editor;
    // They are only read: nothing here edits them.
    const editor = new WeekEditor<Week>(
      {
        read: () => this.#read(zone),
        write: () => Promise.resolve({ kind: 'lost' }),
        after: () => () => undefined,
      },
      ROOM_WEEK,
    );
    const drop = editor.subscribe((state) => {
      this.#set(new Map(this.#states).set(zone, state));
    });
    this.#rooms.set(zone, { editor, drop });
    return editor;
  }

  #set(states: ReadonlyMap<number, WeekState>): void {
    this.#states = states;
    for (const run of this.#listeners) run(states);
  }
}
