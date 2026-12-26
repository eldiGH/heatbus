// How one view gives way to the next, through the browser's own view transitions (`document.startViewTransition`): it
// takes a picture of the page, the page changes, and `app.css` moves the one out and the other in, by `data-way` on
// the document. Into a room's or a device's page and back out, what both views show of it (`data-shared`: its card,
// its name, its temperature) travels from the one place to the other. A browser without them changes at once.

import { prefersReducedMotion } from 'svelte/motion';

/** What of one room or device both views show, as `data-shared` names it after the item's own name: `room-3/name`. */
const PARTS = ['card', 'name', 'temperature'] as const;

/** A change of view. */
export interface Travel {
  /** 1 to the right, -1 to the left, 0 for no motion (`direction` in `lib/route.ts`). */
  way: -1 | 0 | 1;
  /** The room or device gone into or out of (`opened` there), if it is that. */
  item: string | null;
  /** Shows the next view, scrolled to where it is to stand. */
  change: () => Promise<void>;
}

/** The elements that carry a part's name now: a name may stand on one alone, and only while it travels. */
let named: HTMLElement[] = [];
/** The change of view under way. One begun after it ends it. */
let current: ViewTransition | null = null;

function unname(): void {
  for (const element of named) element.style.viewTransitionName = '';
  named = [];
}

/** Gives the parts of `item` that are on the screen their names; whether its card is. */
function name(item: string): boolean {
  unname();
  for (const part of PARTS) {
    const element = document.querySelector<HTMLElement>(`[data-shared="${item}/${part}"]`);
    if (!element) continue;
    const { top, bottom } = element.getBoundingClientRect();
    // From off the screen it would only fly in.
    if (bottom <= 0 || top >= window.innerHeight) continue;
    element.style.viewTransitionName = `shared-${part}`;
    named.push(element);
  }
  return named.some((element) => element.dataset.shared === `${item}/card`);
}

/** Where the page begins on the screen, px from its top. */
function pageTop(): number {
  return document.querySelector('main')?.getBoundingClientRect().top ?? 0;
}

/** What comes in by itself: each child of what a view marks `data-pieces`, but for one that is marked or holds one. */
const PIECES = '[data-pieces] > :not([data-pieces], :has([data-pieces]))';
/** How long a piece takes, ms, and how long after the change the first begins. */
const PIECE_MS = 190;
const FIRST = 20;
/** Off at once and long in settling. */
const PIECE_EASE = 'cubic-bezier(0.22, 0.8, 0.3, 1)';
/** How far a piece comes from, px, and at most what share of the window's width. */
const STEP = 150;
const STEP_SHARE = 0.25;
/**
 * How long after the one before it a piece begins, ms, and how long after the first the last begins at most: where
 * they are many they come closer together, each still in its turn. A piece marked `data-follows` belongs to the one
 * before it and comes in with it.
 */
export const LAG = 45;
const SPREAD = 540;

/** When the last of `turns` pieces has landed, ms after the view began to come in. */
export function landed(turns: number): number {
  return FIRST + Math.min(Math.max(0, turns - 1) * LAG, SPREAD) + PIECE_MS;
}

/** Brings in what is on the screen of the new view, one piece after another: its cards, or a grid's tiles each. */
function stagger(way: number): void {
  const pieces = document.querySelectorAll<HTMLElement>(PIECES);
  const seen = [...pieces].filter((piece) => {
    const { top, bottom } = piece.getBoundingClientRect();
    return bottom > 0 && top < window.innerHeight;
  });
  const from = way * Math.min(STEP, window.innerWidth * STEP_SHARE);
  const turns = seen.filter((piece, at) => at === 0 || !('follows' in piece.dataset)).length;
  const lag = Math.min(LAG, SPREAD / Math.max(1, turns - 1));
  let place = -1;
  for (const piece of seen) {
    if (place < 0 || !('follows' in piece.dataset)) place += 1;
    piece.animate(
      [
        { translate: `${from}px`, opacity: 0 },
        { opacity: 1, offset: 0.6 },
        { translate: '0', opacity: 1 },
      ],
      {
        duration: PIECE_MS,
        delay: FIRST + Math.round(place * lag),
        easing: PIECE_EASE,
        fill: 'backwards',
      },
    );
  }
}

/** Changes the view as `travel` says. */
export function go({ way, item, change }: Travel): void {
  const root = document.documentElement;
  if (way === 0 || prefersReducedMotion.current || !('startViewTransition' in document)) {
    // One under way would go on moving over what is changed at once.
    current?.skipTransition();
    void change();
    return;
  }
  const side = way > 0 ? 'right' : 'left';
  const grows = item !== null && name(item);
  if (!grows) unname();
  root.dataset.way = grows ? 'grow' : side;
  const top = pageTop();
  const transition = document.startViewTransition(async () => {
    await change();
    // Overtaken before the browser had its picture: the names are the next one's by now.
    if (current !== transition) return;
    // The page may have scrolled: its old view stays where it stood on the screen (`app.css`).
    root.style.setProperty('--old-top', `${top - pageTop()}px`);
    // Its card is not on the next view after all: that comes in as a section does, then.
    if (item !== null && grows && !name(item)) root.dataset.way = side;
  });
  current = transition;
  const over = () => {
    if (current !== transition) return;
    current = null;
    unname();
    delete root.dataset.way;
    root.style.removeProperty('--old-top');
  };
  // Not before: the pieces would show in their places for a frame.
  const begun = () => {
    if (current === transition && root.dataset.way !== 'grow') stagger(way);
  };
  // One that is cut short, by the next or by a page out of sight, has changed the view all the same.
  transition.ready.then(begun, () => undefined);
  transition.finished.then(over, over);
}
