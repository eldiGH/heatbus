// The rooms in groups, as the overview lays them out: the house's own, kept on the root (`lib/layout.ts`). While it
// has none a room belongs to the coordinator its unit hangs on, which in a house with a coordinator a floor is the
// floor. The rooms no group holds, or with no unit yet, come last.

import { onDuty } from './format.ts';
import type { Layout } from './layout.ts';
import type { Zone } from './messages.ts';
import { hops, parent, zonesInOrder } from './tree.ts';

/** A group of rooms. */
export interface Group {
  /** What tells it from the others. */
  key: string;
  /** Its heading. */
  title: string;
  /** Its rooms, in order. */
  zones: Zone[];
}

/** The zones in groups: the house's in `layout`, or by coordinator where it has none. Only groups with a room. */
export function grouped(zones: ReadonlyMap<number, Zone>, layout: Layout | null): Group[] {
  return layout === null || layout.length === 0 ? byCoordinator(zones) : byLayout(zones, layout);
}

/** The zones no group of `layout` holds, by number. */
export function ungrouped(zones: ReadonlyMap<number, Zone>, layout: Layout): Zone[] {
  const held = new Set(layout.flatMap((group) => group.zones));
  return zonesInOrder(zones).filter((zone) => !held.has(zone.zone));
}

function byLayout(zones: ReadonlyMap<number, Zone>, layout: Layout): Group[] {
  const groups = layout.map((group, i) => ({
    key: `group ${i}`,
    title: group.name,
    zones: group.zones.flatMap((k) => zones.get(k) ?? []),
  }));
  groups.push({ key: 'none', title: 'Not in a group', zones: ungrouped(zones, layout) });
  return groups.filter((group) => group.zones.length > 0);
}

/** The coordinator a zone's unit hangs on, or the one with its loops where it runs a duty cycle; `null` with neither. */
function coordinatorOf(zone: Zone): string | null {
  if (onDuty(zone)) return zone.board;
  return zone.unit === null ? null : parent(zone.unit);
}

/** Where a coordinator's group comes: the root's first, then the tree's order, the zones with no unit last. */
function rank(coordinator: string | null): number[] {
  if (coordinator === null) return [Infinity];
  return hops(coordinator) ?? [Infinity];
}

function byCoordinator(zones: ReadonlyMap<number, Zone>): Group[] {
  const groups = new Map<string | null, Zone[]>();
  for (const zone of zonesInOrder(zones)) {
    const coordinator = coordinatorOf(zone);
    groups.set(coordinator, [...(groups.get(coordinator) ?? []), zone]);
  }
  return [...groups]
    .sort(([a], [b]) => {
      const [x, y] = [rank(a), rank(b)];
      for (let i = 0; i < Math.max(x.length, y.length); i += 1) {
        const d = (x[i] ?? 0) - (y[i] ?? 0);
        if (d !== 0 && !Number.isNaN(d)) return d;
      }
      return 0;
    })
    .map(([coordinator, list]) => ({
      key: `coordinator ${coordinator ?? 'none'}`,
      title: coordinatorTitle(coordinator),
      zones: list,
    }));
}

/** A coordinator's heading, as the tools name it. */
function coordinatorTitle(coordinator: string | null): string {
  if (coordinator === null) return 'Not controlled yet';
  if (coordinator === 'root') return 'Root coordinator';
  return `Coordinator on port ${coordinator.replaceAll('-', '.')}`;
}
