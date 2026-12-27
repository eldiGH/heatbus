// A zone's levels and its week of them (§8.7; `heatbus_control::levels`): one to eight temperatures, of which the
// first, Normal, is the zone's normal temperature, and 336 half-hour cells, Monday 00:00 first, each the number of the
// level that applies in it: a week is "Normal, except…". The root sends and takes both whole
// (`heatbus_node::admin::feed`: `read_week`, `week`): the cells as 336 characters, `0` for Normal to `7`, and the
// temperatures of levels 1 to 7, `null` for one not in use. With a week it reads, the root tells where each level's
// temperature was last changed from, and when (`heatbus_node::changed`): at the wall, on this page, over MQTT or
// over the bus.
//
// The page edits a week as periods, a stretch of one day on one level, and by painting cells; both change the same
// cells. A level has a colour, fixed for its number, and a temperature, which changes every half hour it has. A
// `WeekEditor` is one week being edited, a zone's or one that rooms share (`lib/shared.ts`): read from the root when the room's page opens and again whenever
// the zone's message says it changed, edited as a draft, and sent whole when saved. Plain TypeScript with its
// effects passed in, and a Svelte store: `$editor` is its `WeekState`.

import { type Command, type Outcome, outcomeWords } from './control.ts';
import { type Sign, type SignEffects, Signs } from './said.ts';
import { clock, clockDay } from './time.ts';

/** Cells a day: half hours. */
export const DAY_CELLS = 48;
/** Days a week, Monday first. */
export const DAYS = 7;
/** Cells a week. */
export const CELLS = DAYS * DAY_CELLS;
/** The levels a room may have, Normal with them. */
export const LEVELS = 8;
/** The first level, which every room has: its normal temperature. */
export const NORMAL = 0;

/** The lowest and the highest temperature a level may have, °C. */
const LOWEST = 5;
const HIGHEST = 30;

/** Which level applies when. */
export interface Shape {
  /** The level of each of its `CELLS` half hours: 0, Normal, to 7. */
  readonly cells: readonly number[];
}

/** A week with its levels. */
export interface Week extends Shape {
  /** The temperatures of levels 1 to 7 in °C, level 1's first; `null` for one not in use. */
  readonly levels: readonly (number | null)[];
}

/** Where a level's temperature was last changed from, and when, in ms since the Unix epoch; `null` for a time the
 * root's clock could not tell. */
export interface LevelChange {
  readonly by: 'wall' | 'page' | 'mqtt' | 'bus';
  readonly at: number | null;
}

/** The last change of each level, Normal's first; `null` where the root noted none. */
export type LevelChanges = readonly (LevelChange | null)[];

/** Nothing noted of any level. */
export const NO_CHANGES: LevelChanges = Array.from({ length: LEVELS }, () => null);

const SOURCES = ['wall', 'page', 'mqtt', 'bus'] as const;

/**
 * The levels' last changes as the root sends them with a week, each `["wall", "2026-12-27T20:14:05Z"]` or `null`.
 * What is not one, or comes from a source this page does not know, is nothing noted: it is told, not edited.
 */
export function decodeChanges(changed: unknown): LevelChanges {
  if (!Array.isArray(changed)) return NO_CHANGES;
  return NO_CHANGES.map((_, level) => {
    const entry: unknown = changed[level];
    if (!Array.isArray(entry)) return null;
    const [by, at] = entry as unknown[];
    const source = SOURCES.find((name) => name === by);
    if (source === undefined) return null;
    const ms = typeof at === 'string' ? Date.parse(at) : NaN;
    return { by: source, at: Number.isNaN(ms) ? null : ms };
  });
}

const CHANGED_FROM: Record<LevelChange['by'], string> = {
  wall: 'at the wall',
  page: 'on this page',
  mqtt: 'over MQTT',
  bus: 'over the bus',
};

/** Where and when a level was last changed, at `now` (`null` while that is not known): "at the wall, 21:14". */
export function changeWords(change: LevelChange, now: number | null): string {
  const from = CHANGED_FROM[change.by];
  if (change.at === null) return from;
  return `${from}, ${now === null ? clock(change.at) : clockDay(change.at, now)}`;
}

/** The days' names, Monday first. */
export const DAY_NAMES = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'] as const;

/** A week with nothing in it: Normal throughout, and no other level. */
export const BLANK: Week = {
  cells: Array.from({ length: CELLS }, () => NORMAL),
  levels: Array.from({ length: LEVELS - 1 }, () => null),
};

/** The temperature of `level` in `week`, °C; `null` for Normal, which the room has, and for one not in use. */
export function levelValue(week: Week, level: number): number | null {
  return week.levels[level - 1] ?? null;
}

/** The colour of `level`, fixed for its number (`app.css`), as a style takes it. */
export function levelColour(level: number): string {
  return `var(--level-${level})`;
}

/** The numbers of the levels in use beside Normal, in their order. */
export function levelsInUse(week: Week): number[] {
  return week.levels.flatMap((value, i) => (value === null ? [] : [i + 1]));
}

/**
 * The week of `cells` and `levels`, as the root sends them; `null` where they are not one. A half hour of a level
 * not in use applies Normal, as on the root, and is shown and kept as Normal.
 */
export function decodeWeek(cells: string, levels: unknown): Week | null {
  if (cells.length !== CELLS || !/^[0-7]*$/.test(cells)) return null;
  if (!Array.isArray(levels) || levels.length !== LEVELS - 1) return null;
  const values: (number | null)[] = [];
  for (const value of levels as unknown[]) {
    if (value !== null && (typeof value !== 'number' || value < LOWEST || value > HIGHEST)) return null;
    values.push(value);
  }
  return {
    cells: Array.from(cells, (c) => ((values[Number(c) - 1] ?? null) === null ? NORMAL : Number(c))),
    levels: values,
  };
}

/** The levels that a week of `cells` and `levels`, as the root sends them, names but has no temperature for: Normal
 * applies in their half hours. */
function bareLevels(cells: string, levels: unknown): number[] {
  const values: readonly unknown[] = Array.isArray(levels) ? levels : [];
  const named = [...new Set(cells)].map(Number).sort((a, b) => a - b);
  return named.filter((level) => level !== NORMAL && (values[level - 1] ?? null) === null);
}

/** The message that makes `week` zone `zone`'s. */
export function weekCommand(zone: number, week: Week): Command {
  const levels = Object.fromEntries(levelsInUse(week).map((level) => [`level_${level}`, levelValue(week, level)]));
  return { type: 'week', zone, cells: week.cells.join(''), ...levels };
}

/** Whether two weeks are the same, their levels with them. */
export function sameWeek(a: Week, b: Week): boolean {
  const same = (x: readonly (number | null)[], y: readonly (number | null)[]) =>
    x.length === y.length && x.every((value, i) => value === y[i]);
  return same(a.cells, b.cells) && same(a.levels, b.levels);
}

/**
 * What `week` applies at the time `at`, by this browser's clock, in a room whose normal temperature is `normal`, °C.
 */
export function valueAt(week: Week, normal: number, at: number): number {
  const then = new Date(at);
  // The browser's days begin with Sunday, the week's with Monday.
  const day = (then.getDay() + DAYS - 1) % DAYS;
  const cell = day * DAY_CELLS + then.getHours() * 2 + Math.floor(then.getMinutes() / 30);
  return levelValue(week, week.cells[cell] ?? NORMAL) ?? normal;
}

/** A stretch of one day on one level: from cell `from` of the day up to, not including, `to`. */
export interface Period {
  from: number;
  to: number;
  /** Its level, 1 to 7. */
  level: number;
}

/** The periods of `day` (0 is Monday), in their order: its stretches of cells on another level than Normal. */
export function periods(week: Shape, day: number): Period[] {
  const found: Period[] = [];
  for (let cell = 0; cell < DAY_CELLS; cell += 1) {
    const level = week.cells[day * DAY_CELLS + cell] ?? NORMAL;
    const last = found.at(-1);
    if (level === NORMAL) continue;
    if (last?.to === cell && last.level === level) last.to = cell + 1;
    else found.push({ from: cell, to: cell + 1, level });
  }
  return found;
}

/** A period with a key that stays its own while it is edited, for the view to move it rather than draw another. */
export interface KeyedPeriod extends Period {
  key: number;
}

/**
 * `now`, a day's periods, each with the key it had in `before`: that of the one that began where it does, else of the
 * one that ended there. One that is new takes a key none has.
 */
export function keyed(before: readonly KeyedPeriod[], now: readonly Period[]): KeyedPeriod[] {
  const left = new Set(before);
  const take = (same: (other: KeyedPeriod) => boolean) => {
    const found = [...left].find(same);
    if (found) left.delete(found);
    return found?.key;
  };
  const begun = now.map(({ from }) => take((other) => other.from === from));
  const keys = now.map(({ to }, i) => begun[i] ?? take((other) => other.to === to));
  let free = Math.max(-1, ...before.map(({ key }) => key));
  return now.map((period, i) => ({ ...period, key: keys[i] ?? (free += 1) }));
}

/** `week` with `day`'s cells from `from` up to `to` on `level`; Normal erases. */
export function painted<S extends Shape>(week: S, day: number, from: number, to: number, level: number): S {
  const first = day * DAY_CELLS + Math.max(0, from);
  const end = day * DAY_CELLS + Math.min(DAY_CELLS, to);
  return { ...week, cells: week.cells.map((cell, i) => (i >= first && i < end ? level : cell)) };
}

/** `week` with `day`'s period `was` become `now`: its old cells Normal, its new ones set, over what was there. */
export function moved<S extends Shape>(week: S, day: number, was: Period, now: Period): S {
  return painted(painted(week, day, was.from, was.to, NORMAL), day, now.from, now.to, now.level);
}

/** `week` with `day`'s cells copied to each of the days `to`. */
export function copied<S extends Shape>(week: S, day: number, to: readonly number[]): S {
  const cells = week.cells.map((cell, i) =>
    to.includes(Math.floor(i / DAY_CELLS)) ? (week.cells[day * DAY_CELLS + (i % DAY_CELLS)] ?? NORMAL) : cell,
  );
  return { ...week, cells };
}

/** `week` with `level`, 1 to 7, at `value` °C: a level not in use comes into use. */
export function withLevel(week: Week, level: number, value: number): Week {
  return { ...week, levels: week.levels.map((had, i) => (i === level - 1 ? value : had)) };
}

/** `week` without `level`, 1 to 7: its half hours become Normal's. */
export function withoutLevel(week: Week, level: number): Week {
  return {
    cells: week.cells.map((cell) => (cell === level ? NORMAL : cell)),
    levels: week.levels.map((had, i) => (i === level - 1 ? null : had)),
  };
}

/** The lowest level not in use, 1 to 7; `null` where every one is. */
export function freeLevel(week: Week): number | null {
  const free = week.levels.indexOf(null);
  return free < 0 ? null : free + 1;
}

/** The time cell `cell` of a day starts at: `06:30`; `24:00` for the day's end. */
export function clockOf(cell: number): string {
  const hours = String(Math.floor(cell / 2)).padStart(2, '0');
  return `${hours}:${cell % 2 === 0 ? '00' : '30'}`;
}

/** How long a new period is, in cells: two hours. */
const NEW_CELLS = 4;
/** Where a day's first period is put, in cells: the night, midnight to 06:00. */
const NIGHT_CELLS = 12;

/**
 * Where a period added to `day` goes: the night in an empty day; else two hours after its last period, or where the
 * day ends there, at the start of its longest empty stretch. `null` where the day is full.
 */
export function roomFor(week: Shape, day: number): { from: number; to: number } | null {
  const taken = periods(week, day);
  const last = taken.at(-1);
  if (!last) return { from: 0, to: NIGHT_CELLS };
  if (last.to < DAY_CELLS) return { from: last.to, to: Math.min(DAY_CELLS, last.to + NEW_CELLS) };
  let longest: { from: number; to: number } | null = null;
  let from = 0;
  for (const period of taken) {
    if (period.from - from > (longest ? longest.to - longest.from : 0)) longest = { from, to: period.from };
    from = period.to;
  }
  return longest && { from: longest.from, to: Math.min(longest.to, longest.from + NEW_CELLS) };
}

/**
 * The temperature a new level starts with: two degrees under `normal`, a setback, or as far under it as no level is
 * yet, a half degree at a time, within `min` to `max`.
 */
export function newValue(week: Week, normal: number, min: number, max: number): number {
  const within = (value: number) => Math.min(max, Math.max(min, Math.round(value * 2) / 2));
  const first = within(normal - 2);
  for (let value = first; value >= min; value -= 0.5) {
    if (value !== normal && !week.levels.includes(value)) return value;
  }
  return first;
}

/** What a week's editor shows. */
export interface WeekState<W extends Shape = Week> {
  /** The week as the root holds it; `null` until it was read. */
  saved: W | null;
  /** Where each of its levels was last changed from, as read with it. */
  changed: LevelChanges;
  /** The levels it names that have no temperature, as read with it: a shared week's that the room was not given. */
  bare: readonly number[];
  /** The week as edited here, where that differs from the root's; else `null`. */
  draft: W | null;
  /** What it waits for the root to do. */
  busy: 'reading' | 'saving' | null;
  /** Why the last read or save failed, until the next. */
  error: string | null;
  /** What became of the last save, until the next change. */
  said: Sign;
  /** The root's week changed while this draft was edited: saving replaces what came. */
  overtaken: boolean;
}

/** What a week's editor does in the world. */
export interface WeekEffects<W extends Shape = Week> extends SignEffects {
  /** Ask the root for the week. */
  read(): Promise<Outcome>;
  /** Ask the root to take `week` in place of `saved`. */
  write(week: W, saved: W): Promise<Outcome>;
}

/** What a week being edited is: a room's, or one that rooms share (`lib/shared.ts`). */
export interface WeekKind<W extends Shape> {
  /** The week a read was answered with; `null` where the answer held none. */
  of(outcome: Outcome & { kind: 'done' }): W | null;
  /** Whether two are the same. */
  same(a: W, b: W): boolean;
}

/** The week a `read_week` was answered with; `null` where the answer held none. */
export function weekOf(outcome: Outcome & { kind: 'done' }): Week | null {
  return outcome.cells === undefined ? null : decodeWeek(outcome.cells, outcome.levels);
}

/** A room's week, with its levels. */
export const ROOM_WEEK: WeekKind<Week> = { of: weekOf, same: sameWeek };

/** One week being edited. */
export class WeekEditor<W extends Shape = Week> {
  readonly #effects: WeekEffects<W>;
  readonly #kind: WeekKind<W>;
  #state: WeekState<W> = {
    saved: null,
    changed: NO_CHANGES,
    bare: [],
    draft: null,
    busy: null,
    error: null,
    said: null,
    overtaken: false,
  };
  /** The version the saved week was read under, as a zone's `week` number is; `null` for none. */
  #version: number | string | null = null;
  /** The version the feed last told. */
  #told: number | string | null = null;
  /** Whether the saved week was read while this feed has been live: a feed lost may have missed a change. */
  #fresh = false;
  /** Counts the reads: an answer counts only for the last. */
  #reads = 0;
  /** The version a read under way was started for; `null` with none under way. */
  #reading: number | string | null = null;
  readonly #signs: Signs;
  readonly #listeners = new Set<(state: WeekState<W>) => void>();

  constructor(effects: WeekEffects<W>, kind: WeekKind<W>) {
    this.#effects = effects;
    this.#kind = kind;
    this.#signs = new Signs(effects, (said) => {
      this.#set({ said });
    });
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: WeekState<W>) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /**
   * What the feed says: the week's version, as a zone's `week` number (`null` with no zone), and whether the feed is
   * live. The week is read when first told, whenever the version moves, and again once a lost feed is back.
   */
  feed(version: number | string | null, live: boolean): void {
    this.#told = version;
    if (!live) {
      this.#fresh = false;
      // A read under way will not be answered: the next live feed reads again.
      this.#reads += 1;
      this.#reading = null;
      if (this.#state.busy === 'reading') this.#set({ busy: null });
      return;
    }
    if (version === null || version === this.#reading) return;
    if (!this.#fresh || version !== this.#version) void this.#read(version);
  }

  /** Read the week again, after a read that failed. */
  retry(): void {
    if (this.#told !== null && this.#reading === null) void this.#read(this.#told);
  }

  /** The user changed the week to `week`. */
  edit(week: W): void {
    const { saved } = this.#state;
    if (saved === null) return;
    const same = this.#kind.same(week, saved);
    this.#signs.clear();
    this.#set({ draft: same ? null : week, error: null, overtaken: same ? false : this.#state.overtaken });
  }

  /** Forget the draft: the root's week is shown again. */
  discard(): void {
    this.#set({ draft: null, error: null, overtaken: false });
  }

  /** Send the draft to the root. */
  async save(): Promise<void> {
    const { draft: sent, saved } = this.#state;
    if (sent === null || saved === null || this.#state.busy === 'saving') return;
    this.#set({ busy: 'saving', error: null });
    const outcome = await this.#effects.write(sent, saved);
    if (outcome.kind !== 'done') {
      this.#set({ busy: null, error: outcomeWords(outcome) });
      return;
    }
    // What was edited while it was sent stays a draft.
    const draft = this.#state.draft;
    this.#set({
      saved: sent,
      draft: draft !== null && !this.#kind.same(draft, sent) ? draft : null,
      busy: null,
      overtaken: false,
    });
    void this.#signs.taken();
  }

  async #read(version: number | string): Promise<void> {
    this.#reads += 1;
    const read = this.#reads;
    this.#reading = version;
    // A week already shown stays while it is read again.
    if (this.#state.saved === null) this.#set({ busy: 'reading', error: null });
    const outcome = await this.#effects.read();
    if (read !== this.#reads) return;
    this.#reading = null;
    const busy = this.#state.busy === 'reading' ? null : this.#state.busy;
    const week = outcome.kind === 'done' ? this.#kind.of(outcome) : null;
    if (week === null) {
      const why = outcome.kind === 'done' ? 'The root’s answer held no week.' : outcomeWords(outcome);
      // A week shown and not read again is still the best there is: said only where there is none.
      this.#set({ busy, error: this.#state.saved === null ? `The week was not read. ${why}` : this.#state.error });
      return;
    }
    this.#version = version;
    this.#fresh = true;
    const { saved, draft } = this.#state;
    const changed = saved !== null && !this.#kind.same(saved, week);
    const kept = draft !== null && !this.#kind.same(draft, week) ? draft : null;
    this.#set({
      saved: week,
      changed: outcome.kind === 'done' ? decodeChanges(outcome.changed) : NO_CHANGES,
      bare: outcome.kind === 'done' ? bareLevels(outcome.cells ?? '', outcome.levels) : [],
      draft: kept,
      busy,
      error: saved === null ? null : this.#state.error,
      overtaken: kept !== null && (this.#state.overtaken || changed),
    });
    // The feed moved on while this was read: read what it tells now.
    if (this.#told !== null && this.#told !== version) void this.#read(this.#told);
  }

  #set(change: Partial<WeekState<W>>): void {
    this.#state = { ...this.#state, ...change };
    for (const run of this.#listeners) run(this.#state);
  }
}
