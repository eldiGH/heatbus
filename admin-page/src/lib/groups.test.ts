import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Group, grouped } from './groups.ts';
import type { Zone } from './messages.ts';
import { below, parent } from './tree.ts';
import { device, zone } from './testing.ts';

function zones(...list: Zone[]): Map<number, Zone> {
  return new Map(list.map((z) => [z.zone, z]));
}

function shown(groups: Group[]): [string, number[]][] {
  return groups.map((g) => [g.title, g.zones.map((z) => z.zone)]);
}

test('rooms are grouped by the coordinator their unit hangs on, the root’s first, those with no unit last', () => {
  const groups = grouped(
    zones(
      zone({ zone: 0, unit: null }),
      zone({ zone: 1, unit: '5-2' }),
      zone({ zone: 2, unit: '1' }),
      zone({ zone: 3, unit: '5-1' }),
      zone({ zone: 4, unit: '2-3-1' }),
      zone({ zone: 5, unit: '4' }),
      // On a duty cycle: with the coordinator that has its loops.
      zone({ zone: 6, unit: null, control: 'duty_cycle', board: '5' }),
    ),
    [],
  );
  assert.deepEqual(shown(groups), [
    ['Root coordinator', [2, 5]],
    ['Coordinator on port 2.3', [4]],
    ['Coordinator on port 5', [1, 3, 6]],
    ['Not controlled yet', [0]],
  ]);
});

test('the house’s own groups come in their order, each room at its place, the rooms of none last', () => {
  const house = zones(zone({ zone: 0 }), zone({ zone: 1 }), zone({ zone: 2 }), zone({ zone: 3, unit: null }));
  const layout = [
    { name: 'Upstairs', zones: [2, 7, 0] },
    { name: 'Cellar', zones: [] },
    { name: 'Garden', zones: [3] },
  ];
  assert.deepEqual(shown(grouped(house, layout)), [
    ['Upstairs', [2, 0]],
    ['Garden', [3]],
    ['Not in a group', [1]],
  ]);
  assert.deepEqual(shown(grouped(house, null)), [
    ['Root coordinator', [0, 1, 2]],
    ['Not controlled yet', [3]],
  ]);
});

test('a device hangs on the coordinator one hop up', () => {
  assert.equal(parent('root'), null);
  assert.equal(parent('3'), 'root');
  assert.equal(parent('5-2'), '5');
  assert.equal(parent('nowhere'), null);
  const devices = new Map(['root', '5-2', '1', '5', '5-1'].map((p) => [p, device(p)]));
  assert.deepEqual(
    below(devices, 'root').map((d) => d.path),
    ['1', '5'],
  );
  assert.deepEqual(
    below(devices, '5').map((d) => d.path),
    ['5-1', '5-2'],
  );
});
