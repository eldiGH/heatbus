// The rooms in groups, as the overview lays them out. Until the house's own
// groups are stored on the root (docs/notes/admin-page.md, "The structure"),
// a room belongs to the coordinator its unit hangs on, which in a house with
// a coordinator a floor is the floor; a zone with no unit yet comes last.

import type { Zone } from './messages.ts';
import { hops, parent, zonesInOrder } from './tree.ts';

/** A group of rooms. */
export interface Group {
  /** The coordinator's path, `null` for the zones with no unit. */
  coordinator: string | null;
  /** Its rooms, by number. */
  zones: Zone[];
}

/** The coordinator a zone's unit hangs on, `null` with no unit. */
function coordinatorOf(zone: Zone): string | null {
  return zone.unit === null ? null : parent(zone.unit);
}

/** Where a group comes: the root's first, then the tree's order, the zones with no unit last. */
function rank(coordinator: string | null): number[] {
  if (coordinator === null) return [Infinity];
  return hops(coordinator) ?? [Infinity];
}

/** The zones in groups, by the coordinator each one's unit hangs on. */
export function grouped(zones: ReadonlyMap<number, Zone>): Group[] {
  const groups = new Map<string | null, Zone[]>();
  for (const zone of zonesInOrder(zones)) {
    const coordinator = coordinatorOf(zone);
    groups.set(coordinator, [...(groups.get(coordinator) ?? []), zone]);
  }
  return [...groups]
    .map(([coordinator, list]) => ({ coordinator, zones: list }))
    .sort((a, b) => {
      const [x, y] = [rank(a.coordinator), rank(b.coordinator)];
      for (let i = 0; i < Math.max(x.length, y.length); i += 1) {
        const d = (x[i] ?? 0) - (y[i] ?? 0);
        if (d !== 0 && !Number.isNaN(d)) return d;
      }
      return 0;
    });
}

/** A group's heading: its coordinator, as the tools name it. */
export function groupTitle(group: Group): string {
  if (group.coordinator === null) return 'No room unit yet';
  if (group.coordinator === 'root') return 'Root coordinator';
  return `Coordinator on port ${group.coordinator.replaceAll('-', ' › ')}`;
}
