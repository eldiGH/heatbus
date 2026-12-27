// Where in the page one is, kept in the address's fragment (`#/rooms/3`): the
// root serves one document, so the views are the app's own, and the fragment
// gives each an address the browser's back button and a bookmark keep
// (docs/notes/admin-page.md, "The structure").

import { SHARED_WEEKS } from './shared.ts';
import { hops, parent } from './tree.ts';

/** The page's sections, as its navigation lists them. */
export const SECTIONS = ['rooms', 'devices', 'settings'] as const;

/** One of the page's sections. */
export type Section = (typeof SECTIONS)[number];

/** A view of the page: a section's overview, or one room's page, one device's, or that of one week that rooms share,
 * by its place. */
export type Route =
  | { view: 'rooms' }
  | { view: 'room'; zone: number }
  | { view: 'devices' }
  | { view: 'device'; path: string }
  | { view: 'settings' }
  | { view: 'week'; week: number };

/** The view a fragment names; the rooms for none, and for one that names nothing. */
export function parse(hash: string): Route {
  const [section, item, ...rest] = hash.replace(/^#\/?/, '').split('/');
  if (rest.length > 0) return { view: 'rooms' };
  switch (section) {
    case 'rooms': {
      if (item === undefined) return { view: 'rooms' };
      // A zone's number as the page writes it, from 1.
      const n = /^[1-9]\d{0,2}$/.test(item) ? Number(item) : null;
      return n === null ? { view: 'rooms' } : { view: 'room', zone: n - 1 };
    }
    case 'devices':
      if (item === undefined) return { view: 'devices' };
      return hops(item) ? { view: 'device', path: item } : { view: 'devices' };
    case 'weeks': {
      // As a zone's, from 1; the settings list them.
      const n = item !== undefined && /^[1-9]\d?$/.test(item) ? Number(item) : null;
      return n === null || n > SHARED_WEEKS ? { view: 'settings' } : { view: 'week', week: n - 1 };
    }
    case 'updates':
      // A section of its own until 22.12.2026, in bookmarks since.
      return { view: 'devices' };
    case 'settings':
      return item === undefined ? { view: section } : { view: 'rooms' };
    case undefined:
    default:
      return { view: 'rooms' };
  }
}

/** A view's fragment, as a link's `href`. */
export function href(route: Route): string {
  switch (route.view) {
    case 'room':
      return `#/rooms/${route.zone + 1}`;
    case 'device':
      return `#/devices/${route.path}`;
    case 'week':
      return `#/weeks/${route.week + 1}`;
    case 'rooms':
    case 'devices':
    case 'settings':
      return `#/${route.view}`;
  }
}

/** The section a view belongs to. */
export function sectionOf(route: Route): Section {
  switch (route.view) {
    case 'room':
      return 'rooms';
    case 'device':
      return 'devices';
    case 'week':
      return 'settings';
    case 'rooms':
    case 'devices':
    case 'settings':
      return route.view;
  }
}

/** Where a view stands among all: its section, then the section's own view, then each room or device in its order. */
function place(route: Route): readonly number[] {
  const section = SECTIONS.indexOf(sectionOf(route));
  switch (route.view) {
    case 'room':
      return [section, route.zone];
    case 'device':
      // The root, whose path has no ports, first.
      return [section, 0, ...(hops(route.path) ?? [])];
    case 'week':
      return [section, route.week];
    case 'rooms':
    case 'devices':
    case 'settings':
      return [section];
  }
}

/**
 * Which way going from one view to another is: 1 to the right, as into a room or on to the next section, -1 to the
 * left, 0 where it is the same view. The views stand in one order, so the way back is always the other way.
 */
export function direction(from: Route, to: Route): -1 | 0 | 1 {
  const [a, b] = [place(from), place(to)];
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const by = (b[i] ?? -1) - (a[i] ?? -1);
    if (by !== 0) return by > 0 ? 1 : -1;
  }
  return 0;
}

/** The name of the room, device or shared week whose page `route` is, for what its row or tile shares with it; `null` for a list. */
export function itemOf(route: Route): string | null {
  if (route.view === 'room') return `room-${route.zone}`;
  if (route.view === 'week') return `week-${route.week}`;
  return route.view === 'device' ? `device-${route.path}` : null;
}

/**
 * The room or device whose page is gone into from a view that lists it, or left for one: from its section's own view,
 * or from the coordinator's it hangs on. `null` for any other change of view.
 */
export function opened(from: Route, to: Route): string | null {
  const [list, item] = direction(from, to) > 0 ? [from, to] : [to, from];
  const listed =
    (item.view === 'room' && list.view === 'rooms') ||
    (item.view === 'week' && list.view === 'settings') ||
    (item.view === 'device' &&
      (list.view === 'devices' || (list.view === 'device' && parent(item.path) === list.path)));
  return listed ? itemOf(item) : null;
}
