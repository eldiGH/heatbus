// How fresh what the page shows is (docs/notes/admin-page.md, "The structure"): for each reading, when it last
// changed as the page saw it, and how often it is measured and read. The root tells no age with a reading, since an
// age in every message would send every device every second; a device that went silent says once since when.

import { span } from './time.ts';

/** When a reading last changed, on the page's clock. */
export interface Mark {
  at: number;
  /** Whether the page saw it change then; else it is the value the page first got, unchanged since `at` at least. */
  seen: boolean;
}

/** The marks of one zone's or one device's readings, by name. */
export type Marks = Readonly<Record<string, Mark>>;

/** Readings by name, `null` where there is none. */
export type Values = Readonly<Record<string, number | null>>;

/**
 * `marks` after the readings `after` came at `at`, which were `before` (`undefined` where these are the first): one
 * that changed is marked at `at`, one that has no value has no mark.
 */
export function marked(marks: Marks | undefined, before: Values | undefined, after: Values, at: number): Marks {
  const next: Record<string, Mark> = {};
  for (const [name, value] of Object.entries(after)) {
    if (value === null) continue;
    const mark = marks?.[name];
    if (before === undefined || mark === undefined) next[name] = mark ?? { at, seen: before !== undefined };
    else next[name] = before[name] === value ? mark : { at, seen: true };
  }
  return next;
}

/** `marks` as if each reading were first got at `at`: what it did before, the page does not claim to know. */
export function unseen(marks: Marks, at: number): Marks {
  return Object.fromEntries(Object.keys(marks).map((name) => [name, { at, seen: false }]));
}

/** How long ago the reading of `mark` changed, in words; `null` with no mark, or one the page just got. */
export function ageWords(mark: Mark | undefined, now: number): string | null {
  if (!mark) return null;
  const age = Math.max(0, now - mark.at);
  if (mark.seen) return age < 1500 ? 'changed just now' : `changed ${span(age)} ago`;
  return age < 10_000 ? null : `no change for ${span(age)}`;
}

/** For how long a device has been silent, in words: since it last answered on the root's clock, now `rootNow`. */
export function silentWords(since: number | null, rootNow: number | null): string {
  if (since === null || rootNow === null) return 'Does not answer';
  return `Silent for ${span(Math.max(0, rootNow - since))}`;
}

// How often a room unit's sensors measure, s: the SCD41 (CO₂) in its low-power mode every 30 s, the others every
// second (`crates/sensors`). The page's own copy: the feed does not carry them.
const CO2_EVERY_S = 30;
// How often the root reads a device below another coordinator, s (`heatbus_node::poll::child::SWEEP_MS`); a zone's
// temperature and humidity come sooner, with its state.
const SWEEP_S = 10;

/** How often the readings of the room unit at `path` are measured, and read by the root, in words. */
export function measuredWords(path: string): string {
  const measured = `Measured every second, CO₂ every ${CO2_EVERY_S} s.`;
  // More than one hop from the root.
  return path.includes('-') ? `${measured} Read through its coordinator every ${SWEEP_S} s.` : measured;
}
