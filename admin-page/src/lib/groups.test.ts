import assert from 'node:assert/strict';
import { test } from 'node:test';

import { grouped, groupTitle } from './groups.ts';
import type { Zone } from './messages.ts';
import { below, parent } from './tree.ts';
import { device, zone } from './testing.ts';

function zones(...list: Zone[]): Map<number, Zone> {
  return new Map(list.map((z) => [z.zone, z]));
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
    ),
  );
  assert.deepEqual(
    groups.map((g) => [g.coordinator, g.zones.map((z) => z.zone)]),
    [
      ['root', [2, 5]],
      ['2-3', [4]],
      ['5', [1, 3]],
      [null, [0]],
    ],
  );
  assert.deepEqual(groups.map(groupTitle), [
    'Root coordinator',
    'Coordinator on port 2 › 3',
    'Coordinator on port 5',
    'No room unit yet',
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
