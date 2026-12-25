// A slider's arithmetic (`views/Slider.svelte`): where a value lies along its track, which value a place on the
// track is, and what a key makes of it.

import { stepped } from './control.ts';

/** Where `value` lies from `min`, 0, to `max`, 1; within them. */
export function fractionOf(value: number, min: number, max: number): number {
  return max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;
}

/**
 * The value at `fraction` of the track, on a whole `step` as the buttons' are, within `min` to `max`; the track's
 * ends are the limits themselves, also where those are on no step.
 */
export function valueAt(fraction: number, min: number, max: number, step: number): number {
  if (fraction <= 0) return min;
  if (fraction >= 1) return max;
  const value = min + Math.min(1, Math.max(0, fraction)) * (max - min);
  // Tenths at the finest: no 20.500000000000004.
  return Math.min(max, Math.max(min, Math.round(Math.round(value / step) * step * 10) / 10));
}

/** How many steps Page Up and Page Down move. */
const PAGE = 4;

/** What `key` makes of `value`, as a slider's keys go; `null` for a key that is none of them. */
export function keyed(key: string, value: number, min: number, max: number, step: number): number | null {
  switch (key) {
    case 'ArrowRight':
    case 'ArrowUp':
      return stepped(value, 1, min, max, step);
    case 'ArrowLeft':
    case 'ArrowDown':
      return stepped(value, -1, min, max, step);
    case 'PageUp':
      return stepped(value, PAGE, min, max, step);
    case 'PageDown':
      return stepped(value, -PAGE, min, max, step);
    case 'Home':
      return min;
    case 'End':
      return max;
    default:
      return null;
  }
}
