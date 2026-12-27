// A room's week copied to other rooms (§8.7, docs/notes/admin-page.md, "A week copied to other rooms"): its shape,
// which level when, and its levels, at temperatures that suit the other room or at this one's. Normal's temperature
// stays each room's. It is a copy and no link: a later change of either week changes that one alone.
//
// Each room chosen has its week read at once, so that the page can show what it would get before anything is sent.
// `WeekCopy` holds the rooms chosen and how each fared; plain TypeScript with its effects passed in, and a Svelte
// store: `$copies` is its `ReadonlyMap`.

import { type Outcome, outcomeWords } from './control.ts';
import { onDuty } from './format.ts';
import type { Zone } from './messages.ts';
import { type House, zonesInOrder } from './tree.ts';
import { NORMAL, type Week, weekOf } from './week.ts';

/**
 * Which temperatures the levels of a copied week have in the room it goes to: that room's `own`, or `same` as in the
 * room it is from. Its own is what it has for that level already, where that is a setback as here, or as here warmer
 * than Normal; else as far from its Normal as here. So a night two degrees cooler is that in every room, and never a
 * warmer one where a room is kept cooler all day.
 */
export type Temperatures = 'own' | 'same';

/** The rooms zone `from`'s week can be copied to: every other that heats by a week, a duty cycle having none. */
export function copyTargets(house: Pick<House, 'zones'>, from: number): Zone[] {
  return zonesInOrder(house.zones).filter((zone) => zone.zone !== from && !onDuty(zone));
}

/**
 * What `room`, whose own week is `own`, has once `week` is copied to it from a room whose normal temperature is
 * `normal`. A temperature that comes with the copy is kept within the room's limits; one it had stays as it is.
 */
export function copyOf(
  week: Week,
  normal: number,
  own: Week,
  temperatures: Temperatures,
  room: Pick<Zone, 'min' | 'max' | 'normal'>,
): Week {
  const within = (value: number) => Math.min(room.max, Math.max(room.min, Math.round(value * 10) / 10));
  return {
    cells: week.cells,
    levels: week.levels.map((value, i) => {
      if (value === null || temperatures === 'same') return value === null ? null : within(value);
      const had = own.levels[i] ?? null;
      const alike = had !== null && Math.sign(had - room.normal) === Math.sign(value - normal);
      return alike ? had : within(room.normal + value - normal);
    }),
  };
}

/** Whether `week` has a half hour on another level than Normal, which a copy over it replaces. */
export function hasPeriods(week: Week): boolean {
  return week.cells.some((level) => level !== NORMAL);
}

/** A room chosen, or copied to. */
export interface Copy {
  /** `reading` its own week, `chosen`, `copying` to it, or `done`: it is chosen no more, and has the week. */
  readonly step: 'reading' | 'chosen' | 'copying' | 'done';
  /** Its own week, as read when it was chosen; `null` until then, or where that failed. */
  readonly own: Week | null;
  /** The week that was copied, once `done`: said only while that is still this room's. */
  readonly of: Week | null;
  /** Why its week was not read, or not set. */
  readonly error: string | null;
}

/** What the copying does in the world. */
export interface CopyEffects {
  /** Ask the root for `zone`'s week. */
  read(zone: number): Promise<Outcome>;
  /** Ask the root to take `week` as `zone`'s. */
  write(zone: number, week: Week): Promise<Outcome>;
}

/** The rooms a week is being copied to. */
export class WeekCopy {
  readonly #effects: CopyEffects;
  #rooms: ReadonlyMap<number, Copy> = new Map();
  #copying = false;
  readonly #listeners = new Set<(rooms: ReadonlyMap<number, Copy>) => void>();

  constructor(effects: CopyEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (rooms: ReadonlyMap<number, Copy>) => void): () => void {
    this.#listeners.add(run);
    run(this.#rooms);
    return () => this.#listeners.delete(run);
  }

  /** Choose room `zone`, and read its week. */
  async choose(zone: number): Promise<void> {
    if (this.#copying) return;
    const reading: Copy = { step: 'reading', own: null, of: null, error: null };
    this.#put(zone, reading);
    const { own, error } = await this.#read(zone);
    // Chosen no more, or anew, or being copied to already, meanwhile.
    if (this.#rooms.get(zone) !== reading) return;
    this.#put(zone, { ...reading, step: 'chosen', own, error });
  }

  /** Choose room `zone` no more. */
  leave(zone: number): void {
    if (this.#copying) return;
    const rooms = new Map(this.#rooms);
    rooms.delete(zone);
    this.#set(rooms);
  }

  /** Forget every room: nothing is chosen, and nothing said of those copied to. */
  clear(): void {
    if (!this.#copying) this.#set(new Map());
  }

  /**
   * Copy `week`, of a room whose normal temperature is `normal`, to the rooms chosen, one after another, each of
   * those still among `targets`. A room's own week is read again just before: its ring may have changed a level since
   * it was chosen. A room that is not done stays chosen and says why; with no answer the rest are not asked, as the
   * feed is most likely gone.
   */
  async copy(week: Week, normal: number, temperatures: Temperatures, targets: readonly Zone[]): Promise<void> {
    if (this.#copying) return;
    this.#copying = true;
    for (const target of targets) {
      const { zone } = target;
      const chosen = this.#rooms.get(zone);
      if (chosen === undefined || chosen.step === 'done') continue;
      this.#put(zone, { ...chosen, step: 'copying', error: null });
      const { own, error, lost } = await this.#read(zone);
      if (own === null) {
        this.#put(zone, { ...chosen, step: 'chosen', error });
        if (lost) break;
        continue;
      }
      const outcome = await this.#effects.write(zone, copyOf(week, normal, own, temperatures, target));
      if (outcome.kind === 'done') this.#put(zone, { step: 'done', own: null, of: week, error: null });
      else this.#put(zone, { step: 'chosen', own, of: null, error: outcomeWords(outcome) });
      if (outcome.kind === 'lost') break;
    }
    this.#copying = false;
  }

  /** Room `zone`'s week, or why it was not read, and whether for want of an answer. */
  async #read(zone: number): Promise<{ own: Week | null; error: string | null; lost: boolean }> {
    const outcome = await this.#effects.read(zone);
    if (outcome.kind !== 'done') {
      const error = `Its week was not read. ${outcomeWords(outcome)}`;
      return { own: null, error, lost: outcome.kind === 'lost' };
    }
    const own = weekOf(outcome);
    return { own, error: own === null ? 'Its week was not read: the root’s answer held none.' : null, lost: false };
  }

  #put(zone: number, copy: Copy): void {
    this.#set(new Map(this.#rooms).set(zone, copy));
  }

  #set(rooms: ReadonlyMap<number, Copy>): void {
    this.#rooms = rooms;
    for (const run of this.#listeners) run(rooms);
  }
}
