// A zone's temperatures since the page opened, drawn as a small graph in SVG
// (the page draws its graphs itself: no chart library, `default-src 'self'`).
// Steps, not slopes: the root sends a temperature when it changes, so it held
// until the next.

import type { Sample } from './tree.ts';

/** A graph's paths and the target's height, in the box's own units. */
export interface Spark {
  /** The temperature's line. */
  line: string;
  /** The area under it, closed along the bottom. */
  area: string;
  /** The target's height, where there is one and it falls in the box. */
  target: number | null;
}

/** The span of temperatures a graph shows at the least, °C: a steady room is not drawn as a storm. */
export const MIN_SPAN = 1;

/** The shortest time a graph spans, ms: one just opened is not a dot. */
export const MIN_WINDOW_MS = 60_000;

/** Rounded to 0.1, enough for a box a few hundred units wide. */
function r(x: number): number {
  return Math.round(x * 10) / 10;
}

/**
 * `samples` drawn in a box `width` by `height` over the last `windowMs` before `now`, or from the first of them where
 * that is later (but over `MIN_WINDOW_MS` at least), with `target` among them; `null` with nothing to draw (one sample
 * stands until now).
 */
export function spark(
  samples: readonly Sample[],
  now: number,
  windowMs: number,
  width: number,
  height: number,
  target: number | null,
): Spark | null {
  const first = samples[0];
  if (!first) return null;
  const from = Math.max(now - windowMs, Math.min(first.at, now - MIN_WINDOW_MS));
  const span = now - from;
  // The last sample before the window still holds at its start.
  const before = samples.filter((s) => s.at <= from).at(-1);
  const inside = samples.filter((s) => s.at > from && s.at <= now);
  const points = [...(before ? [{ at: from, value: before.value }] : []), ...inside];
  const last = points.at(-1);
  if (!last) return null;
  points.push({ at: now, value: last.value });
  const values = [...points.map((p) => p.value), ...(target === null ? [] : [target])];
  let lo = Math.min(...values);
  let hi = Math.max(...values);
  if (hi - lo < MIN_SPAN) {
    const mid = (hi + lo) / 2;
    lo = mid - MIN_SPAN / 2;
    hi = mid + MIN_SPAN / 2;
  }
  // A little room above and below, so the line never runs along the edge.
  const pad = (hi - lo) * 0.12;
  lo -= pad;
  hi += pad;
  const x = (at: number): number => r(((at - from) / span) * width);
  const y = (v: number): number => r(height - ((v - lo) / (hi - lo)) * height);
  const start = points[0];
  if (!start) return null;
  let line = `M${String(x(start.at))},${String(y(start.value))}`;
  for (let i = 1; i < points.length; i += 1) {
    const p = points[i];
    const prev = points[i - 1];
    if (!p || !prev) continue;
    line += `H${String(x(p.at))}`;
    if (p.value !== prev.value) line += `V${String(y(p.value))}`;
  }
  const area = `${line}V${String(height)}H${String(x(start.at))}Z`;
  return { line, area, target: target === null ? null : y(target) };
}
