// How far down each view stood when it was left, so that going back from a room's page does not lose one's place
// among the rooms. A room's, a device's or a shared week's own page always opens at its top.

import { type Route, href } from './route.ts';

/** The views' places, in px from the top. */
export class Places {
  readonly #tops = new Map<string, number>();

  /** `route` is being left, scrolled to `top`. */
  leave(route: Route, top: number): void {
    this.#tops.set(href(route), top);
  }

  /** Where `route` is to stand as it is shown: a list where it was left, anything else at its top. */
  arrive(route: Route): number {
    if (route.view === 'room' || route.view === 'device' || route.view === 'week') return 0;
    return this.#tops.get(href(route)) ?? 0;
  }
}
