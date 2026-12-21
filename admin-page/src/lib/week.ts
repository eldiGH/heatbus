// A zone's week (§8.2; `heatbus_control::schedule`): 336 half-hour cells, Monday 00:00 first, each a temperature
// or empty, which is the zone's normal temperature: a week is "normal, except…". The root sends and takes it whole,
// its bytes in base64 (`heatbus_node::admin::feed`: `read_week`, `week`): 0 to 250 are 5.0 to 30.0 °C, 255 is empty.
//
// The page edits a week as periods, a stretch of one day at one temperature, and by painting cells; both change
// the same cells. A `WeekEditor` is one zone's week being edited: read from the root when the room's page opens and
// again whenever the zone's message says it changed, edited as a draft, and sent whole when saved. Plain
// TypeScript with its effects passed in, and a Svelte store: `$editor` is its `WeekState`.

import { type Outcome, outcomeWords } from './control.ts';

/** Cells a day: half hours. */
export const DAY_CELLS = 48;
/** Days a week, Monday first. */
export const DAYS = 7;
/** Cells a week. */
export const CELLS = DAYS * DAY_CELLS;

/** The lowest temperature a cell holds, °C: the byte 0. */
const LOWEST = 5;
/** The highest byte that is a temperature: 30.0 °C. */
const HIGHEST_BYTE = 250;
/** The byte of an empty cell. */
const EMPTY_BYTE = 255;

/** A cell: its temperature in °C, or `null` for the zone's normal temperature. */
export type Cell = number | null;
/** A week: its `CELLS` cells. */
export type Week = readonly Cell[];

/** The days' names, Monday first. */
export const DAY_NAMES = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'] as const;

/** A week with nothing in it: the normal temperature throughout. */
export const BLANK: Week = Array.from({ length: CELLS }, () => null);

/** The week in `cells`, as the root sends it; `null` where it is not one. */
export function decodeWeek(cells: string): Week | null {
  let bytes: string;
  try {
    bytes = atob(cells);
  } catch {
    return null;
  }
  if (bytes.length !== CELLS) return null;
  // A reserved byte, 251 to 254, counts as empty, as the root's evaluation takes it.
  return Array.from(bytes, (c) => {
    const byte = c.charCodeAt(0);
    return byte <= HIGHEST_BYTE ? LOWEST + byte / 10 : null;
  });
}

/** `week` as the root takes it. */
export function encodeWeek(week: Week): string {
  const bytes = week.map((cell) =>
    cell === null ? EMPTY_BYTE : Math.min(HIGHEST_BYTE, Math.max(0, Math.round((cell - LOWEST) * 10))),
  );
  return btoa(String.fromCharCode(...bytes));
}

/** Whether two weeks are the same. */
export function sameWeek(a: Week, b: Week): boolean {
  return a.length === b.length && a.every((cell, i) => cell === b[i]);
}

/** A stretch of one day at one temperature: from cell `from` of the day up to, not including, `to`. */
export interface Period {
  from: number;
  to: number;
  /** °C. */
  value: number;
}

/** The periods of `day` (0 is Monday), in their order: its stretches of cells that hold a temperature. */
export function periods(week: Week, day: number): Period[] {
  const found: Period[] = [];
  for (let cell = 0; cell < DAY_CELLS; cell += 1) {
    const value = week[day * DAY_CELLS + cell] ?? null;
    const last = found.at(-1);
    if (value === null) continue;
    if (last?.to === cell && last.value === value) last.to = cell + 1;
    else found.push({ from: cell, to: cell + 1, value });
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

/** `week` with `day`'s cells from `from` up to `to` set to `value`. */
export function painted(week: Week, day: number, from: number, to: number, value: Cell): Week {
  const first = day * DAY_CELLS + Math.max(0, from);
  const end = day * DAY_CELLS + Math.min(DAY_CELLS, to);
  return week.map((cell, i) => (i >= first && i < end ? value : cell));
}

/** `week` with `day`'s period `was` become `now`: its old cells emptied, its new ones set, over what was there. */
export function moved(week: Week, day: number, was: Period, now: Period): Week {
  return painted(painted(week, day, was.from, was.to, null), day, now.from, now.to, now.value);
}

/** `week` with `day`'s cells copied to each of the days `to`. */
export function copied(week: Week, day: number, to: readonly number[]): Week {
  return week.map((cell, i) =>
    to.includes(Math.floor(i / DAY_CELLS)) ? (week[day * DAY_CELLS + (i % DAY_CELLS)] ?? null) : cell,
  );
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
export function roomFor(week: Week, day: number): { from: number; to: number } | null {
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
 * The temperature a new period starts with: the week's last period's, as a week mostly repeats one; in an empty
 * week two degrees under `normal`, a setback, within `min` to `max`.
 */
export function newValue(week: Week, normal: number, min: number, max: number): number {
  const last = week.filter((cell) => cell !== null).at(-1);
  return last ?? Math.min(max, Math.max(min, Math.round((normal - 2) * 2) / 2));
}

/** How long "Saved" is said, ms. */
export const SAID_MS = 4000;

/** What a week's editor shows. */
export interface WeekState {
  /** The week as the root holds it; `null` until it was read. */
  saved: Week | null;
  /** The week as edited here, where that differs from the root's; else `null`. */
  draft: Week | null;
  /** What it waits for the root to do. */
  busy: 'reading' | 'saving' | null;
  /** Why the last read or save failed, until the next. */
  error: string | null;
  /** The draft was just saved: said for `SAID_MS`. */
  justSaved: boolean;
  /** The root's week changed while this draft was edited: saving replaces what came. */
  overtaken: boolean;
}

/** What a week's editor does in the world. */
export interface WeekEffects {
  /** Ask the root for the zone's week. */
  read(): Promise<Outcome>;
  /** Ask the root to take `cells` as the zone's week. */
  write(cells: string): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** One zone's week being edited. */
export class WeekEditor {
  readonly #effects: WeekEffects;
  #state: WeekState = { saved: null, draft: null, busy: null, error: null, justSaved: false, overtaken: false };
  /** The zone's `week` number the saved week was read under; `null` for none. */
  #version: number | null = null;
  /** The number the feed last told. */
  #told: number | null = null;
  /** Whether the saved week was read while this feed has been live: a feed lost may have missed a change. */
  #fresh = false;
  /** Counts the reads: an answer counts only for the last. */
  #reads = 0;
  /** The number a read under way was started for; `null` with none under way. */
  #reading: number | null = null;
  #cancelSaid: (() => void) | null = null;
  readonly #listeners = new Set<(state: WeekState) => void>();

  constructor(effects: WeekEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: WeekState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /**
   * What the feed says: the zone's `week` number (`null` with no zone), and whether the feed is live. The week is
   * read when first told, whenever the number moves, and again once a lost feed is back.
   */
  feed(version: number | null, live: boolean): void {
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
  edit(week: Week): void {
    const { saved } = this.#state;
    if (saved === null) return;
    const same = sameWeek(week, saved);
    this.#said(false);
    this.#set({ draft: same ? null : week, error: null, overtaken: same ? false : this.#state.overtaken });
  }

  /** Forget the draft: the root's week is shown again. */
  discard(): void {
    this.#set({ draft: null, error: null, overtaken: false });
  }

  /** Send the draft to the root. */
  async save(): Promise<void> {
    const sent = this.#state.draft;
    if (sent === null || this.#state.busy === 'saving') return;
    this.#set({ busy: 'saving', error: null });
    const outcome = await this.#effects.write(encodeWeek(sent));
    if (outcome.kind !== 'done') {
      this.#set({ busy: null, error: outcomeWords(outcome) });
      return;
    }
    // What was edited while it was sent stays a draft.
    const draft = this.#state.draft;
    this.#set({
      saved: sent,
      draft: draft !== null && !sameWeek(draft, sent) ? draft : null,
      busy: null,
      overtaken: false,
    });
    this.#said(true);
  }

  async #read(version: number): Promise<void> {
    this.#reads += 1;
    const read = this.#reads;
    this.#reading = version;
    // A week already shown stays while it is read again.
    if (this.#state.saved === null) this.#set({ busy: 'reading', error: null });
    const outcome = await this.#effects.read();
    if (read !== this.#reads) return;
    this.#reading = null;
    const busy = this.#state.busy === 'reading' ? null : this.#state.busy;
    const week = outcome.kind === 'done' && outcome.cells !== undefined ? decodeWeek(outcome.cells) : null;
    if (week === null) {
      const why = outcome.kind === 'done' ? 'The root’s answer held no week.' : outcomeWords(outcome);
      // A week shown and not read again is still the best there is: said only where there is none.
      this.#set({ busy, error: this.#state.saved === null ? `The week was not read. ${why}` : this.#state.error });
      return;
    }
    this.#version = version;
    this.#fresh = true;
    const { saved, draft } = this.#state;
    const changed = saved !== null && !sameWeek(saved, week);
    const kept = draft !== null && !sameWeek(draft, week) ? draft : null;
    this.#set({
      saved: week,
      draft: kept,
      busy,
      error: saved === null ? null : this.#state.error,
      overtaken: kept !== null && (this.#state.overtaken || changed),
    });
    // The feed moved on while this was read: read what it tells now.
    if (this.#told !== null && this.#told !== version) void this.#read(this.#told);
  }

  /** Say "Saved" for a while, or stop saying it. */
  #said(saved: boolean): void {
    this.#cancelSaid?.();
    this.#cancelSaid = saved
      ? this.#effects.after(SAID_MS, () => {
          this.#cancelSaid = null;
          this.#set({ justSaved: false });
        })
      : null;
    if (this.#state.justSaved !== saved) this.#set({ justSaved: saved });
  }

  #set(change: Partial<WeekState>): void {
    this.#state = { ...this.#state, ...change };
    for (const run of this.#listeners) run(this.#state);
  }
}
