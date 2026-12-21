// How the page moves: its durations, how long a bar takes to its next figure, and which rows of a list changed
// places. The curve is one, `cubicOut` here and `--ease` in `app.css`, and the durations are there too. What the
// views hang on their elements is `views/moves.ts`.

/** What answers a press or the pointer, ms (`--quick`). */
export const QUICK_MS = 160;
/** What appears, goes or changes places, ms (`--move`). */
export const MOVE_MS = 280;

/** How much longer than its next figure takes to come a bar moves: one a little late does not stop it. */
const SPARE = 1.15;
/** The longest a bar takes to a figure, ms: a grandchild's come with the root's sweep, every 10 s. */
const SLOWEST_MS = 10_000;

/**
 * How long a bar takes to each figure it is given: a little longer than the next one takes to come, so that it moves on
 * evenly, however far apart they are, and does not stop between them.
 */
export class Pace {
  #value: number | null = null;
  #at = 0;
  /** How far apart the figures come, ms; `null` until two have. */
  #apart: number | null = null;

  /** How long, in ms, the bar takes to `value`, 0 to 100, which came at `now`, ms. */
  next(value: number, now: number): number {
    const last = this.#value;
    const apart = Math.min(SLOWEST_MS, now - this.#at);
    this.#value = value;
    this.#at = now;
    // The first figure is shown as it is.
    if (last === null) return 0;
    // Begun again: what the last run's figures did says nothing of this one's.
    if (value < last) {
      this.#apart = null;
      return MOVE_MS;
    }
    this.#apart = this.#apart === null ? apart : (this.#apart + apart) / 2;
    // Nothing comes after the end.
    return value >= 100 ? MOVE_MS : this.#apart * SPARE;
  }
}

/**
 * How far above (negative) or below its place in `now` each row of both lists would stand, had those in both kept
 * their order of `before`; only those that would. Rows in one list alone do not count: they grow in or close up, and
 * push the rest as they do. The lists are the rows' keys, `height` a row's height.
 */
export function shifts(
  before: readonly string[],
  now: readonly string[],
  height: (key: string) => number,
): Map<string, number> {
  const tops = (list: readonly string[], other: readonly string[]) => {
    const kept = new Set(other);
    const places = new Map<string, number>();
    let top = 0;
    for (const key of list) {
      if (!kept.has(key)) continue;
      places.set(key, top);
      top += height(key);
    }
    return places;
  };
  const old = tops(before, now);
  const moved = new Map<string, number>();
  for (const [key, top] of tops(now, before)) {
    const by = (old.get(key) ?? top) - top;
    if (by !== 0) moved.set(key, by);
  }
  return moved;
}
