// What the views hang on their elements to have them move (`lib/motion.ts` has the durations). Svelte plays these
// through the Web Animations API, which `app.css`'s rule for `prefers-reduced-motion` does not reach, so they ask for
// it themselves: use these, not `svelte/transition` or `svelte/animate`.

import type { AnimationConfig } from 'svelte/animate';
import { cubicOut } from 'svelte/easing';
import { prefersReducedMotion } from 'svelte/motion';
import type { TransitionConfig } from 'svelte/transition';

import { MOVE_MS } from '../lib/motion.ts';

/** `ms`, or none where the system asks for less motion. */
export function lasting(ms: number): number {
  return prefersReducedMotion.current ? 0 : ms;
}

/** Fades in and out in its place: for what takes no room of its own, or stands beside something. */
export function appear(node: Element): TransitionConfig {
  const opacity = Number(getComputedStyle(node).opacity);
  return { duration: lasting(MOVE_MS), easing: cubicOut, css: (t) => `opacity: ${t * opacity}` };
}

const HEIGHTS = [
  'height',
  'padding-top',
  'padding-bottom',
  'margin-top',
  'margin-bottom',
  'border-top-width',
  'border-bottom-width',
] as const;

/**
 * Grows into its place and closes up out of it, so that what is below moves and does not jump. Unlike Svelte's
 * `slide`, it takes the gap of the column it stands in along.
 */
export function fold(node: Element): TransitionConfig {
  const style = getComputedStyle(node);
  const opacity = Number(style.opacity);
  const sizes = HEIGHTS.map((name) => [name, parseFloat(style.getPropertyValue(name)) || 0] as const);
  const column = node.parentElement && getComputedStyle(node.parentElement);
  const gap =
    column?.display.endsWith('flex') && column.flexDirection === 'column' ? parseFloat(column.rowGap) || 0 : 0;
  return {
    duration: lasting(MOVE_MS),
    easing: cubicOut,
    css: (t, u) =>
      `overflow: hidden; min-height: 0; opacity: ${t * opacity};` +
      sizes.map(([name, px]) => `${name}: ${px * t - (name === 'margin-bottom' ? gap * u : 0)}px;`).join(''),
  };
}

/** In a keyed `each`: glides to its new place. Unlike Svelte's `flip`, it never stretches what changed its size. */
export function glide(_: Element, { from, to }: { from: DOMRect; to: DOMRect }): AnimationConfig {
  const [x, y] = [from.left - to.left, from.top - to.top];
  return {
    duration: x === 0 && y === 0 ? 0 : lasting(MOVE_MS),
    easing: cubicOut,
    css: (_t, u) => `translate: ${x * u}px ${y * u}px`,
  };
}

/** Below this the navigation is along the bottom (`Shell.svelte`), and a view as wide as the screen. */
const NARROW = '(width < 720px)';
/** How far a view moves on a wide screen, px: across all of it would be a long way for the eye. */
const STEP = 72;

/** A view's way between its place and its side: `side` is 1 for the right, -1 for the left, 0 for no motion. */
function across(side: number, gone: (u: number) => number): TransitionConfig {
  const narrow = matchMedia(NARROW).matches;
  const by = side * (narrow ? window.innerWidth : STEP);
  return {
    duration: side === 0 ? 0 : lasting(MOVE_MS),
    easing: cubicOut,
    css: (_, u) => `translate: ${by * u}px;` + (narrow ? '' : `opacity: ${1 - gone(u)}`),
  };
}

/** A view comes in, going `way` (`direction` in `lib/route.ts`). */
export function enter(_: Element, way: number): TransitionConfig {
  return across(way, (u) => u);
}

/** The view before it goes out, the same way; on a wide screen it is gone sooner, so that the two are not read at once. */
export function leave(_: Element, way: number): TransitionConfig {
  return across(-way, (u) => Math.min(1, u * 2));
}
