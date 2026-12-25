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

/** What `carried` takes for a line's value: a stepper's, or one marked. */
const VALUE = 'output, [data-value]';

/**
 * A copy of `text` goes from where `from` stands to where `to` does, growing or shrinking to its size, and is gone
 * as it arrives: for a value that changes its place on the page. Nothing where the system asks for less motion.
 */
function travel(from: Element, to: Element, text: string): void {
  const duration = lasting(MOVE_MS * 1.5);
  if (duration === 0) return;
  const [a, b] = [from.getBoundingClientRect(), to.getBoundingClientRect()];
  const [style, end] = [getComputedStyle(from), getComputedStyle(to)];
  const copy = document.createElement('span');
  copy.textContent = text;
  copy.setAttribute('aria-hidden', 'true');
  Object.assign(copy.style, {
    position: 'fixed',
    zIndex: '5',
    left: `${a.left}px`,
    top: `${a.top}px`,
    width: `${a.width}px`,
    textAlign: 'center',
    fontFamily: style.fontFamily,
    fontSize: style.fontSize,
    fontWeight: style.fontWeight,
    fontVariantNumeric: style.fontVariantNumeric,
    letterSpacing: style.letterSpacing,
    lineHeight: `${a.height}px`,
    color: style.color,
    pointerEvents: 'none',
  });
  document.body.append(copy);
  const there = {
    translate: `${b.left + b.width / 2 - a.left - a.width / 2}px ${b.top + b.height / 2 - a.top - a.height / 2}px`,
    scale: String(parseFloat(end.fontSize) / parseFloat(style.fontSize)),
  };
  const gone = (): void => {
    copy.remove();
  };
  copy
    .animate(
      [
        { translate: '0 0', scale: '1', opacity: 1 },
        { ...there, opacity: 1, offset: 0.75 },
        { ...there, opacity: 0 },
      ],
      { duration, easing: 'cubic-bezier(0.33, 1, 0.68, 1)' },
    )
    .finished.then(gone, gone);
}

/**
 * As `fold`, for a line whose value stood, or will stand, in `other`'s place: as the line comes, a copy of its
 * value goes there from `other`'s, and as it leaves (`back`), back to it. Called before either has moved, so both
 * are measured where they stand.
 */
export function carried(
  node: Element,
  { other, back }: { other: () => Element | undefined; back: boolean },
): TransitionConfig {
  const [here, there] = [node.querySelector(VALUE), other()?.querySelector(VALUE)];
  if (here && there) {
    if (back) travel(here, there, here.textContent);
    else travel(there, here, here.textContent);
  }
  return fold(node);
}
