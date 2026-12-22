import assert from 'node:assert/strict';
import { test } from 'node:test';

import { encode } from './control.ts';
import type { Channel, Device, Zone } from './messages.ts';
import {
  ZONES,
  freeZone,
  placeForm,
  placeSettings,
  roomsWithoutUnit,
  unitChoices,
  unitError,
  unitLoss,
} from './place.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';

/** Channels, each in the zone given. */
function channels(...zones: (number | null)[]): Channel[] {
  return zones.map((k) => ({ zone: k, nc: false, valve: 'open', feed: 'off' }));
}

function house(zones: Zone[], devices: Device[]): House {
  return {
    ...EMPTY,
    zones: new Map(zones.map((z) => [z.zone, z])),
    devices: new Map(devices.map((d) => [d.path, d])),
  };
}

const HALL = zone({ zone: 0, name: 'Hall', unit: '1', board: 'root', channels: 0b11, other: 0b10, loops: 82.5 });
const STUDY = zone({ zone: 1, name: 'Study', unit: '5-2', board: '5', channels: 0b10 });
const ATTIC = zone({ zone: 2, name: 'Attic', unit: null });
const HOUSE = house(
  [HALL, STUDY, ATTIC],
  [
    device('root', { kind: 'coordinator', channels: channels(0, 0, 7, null) }),
    device('1'),
    device('5', { kind: 'coordinator', channels: channels(null, 1) }),
    device('5-1'),
    device('5-2'),
  ],
);

test('a room’s unit, and the message that sets it', () => {
  assert.deepEqual([placeForm(HALL), placeForm(ATTIC)], [{ unit: '1' }, { unit: '' }]);
  assert.equal(encode(4, placeSettings(3, { unit: '5-1' })), '{"type":"zone_settings","zone":3,"unit":"5-1","id":4}');
  assert.deepEqual(placeSettings(3, { unit: '' }), { type: 'zone_settings', zone: 3, unit: null });
});

test('the units to choose from say whose they are', () => {
  assert.deepEqual(unitChoices(HOUSE, HALL, '1'), [
    ['', 'None'],
    ['1', 'Port 1'],
    ['5-1', 'Port 5 › 1, in no room'],
    ['5-2', 'Port 5 › 2, Study’s'],
  ]);
  assert.deepEqual(unitChoices(HOUSE, HALL, '3').at(-1), ['3', 'Port 3, not found there']);
});

test('what another room loses is said before it is saved', () => {
  assert.equal(unitLoss(HOUSE, HALL, placeForm(HALL)), null);
  assert.equal(unitLoss(HOUSE, ATTIC, placeForm(ATTIC)), null, 'no unit is nobody’s');
  assert.equal(unitLoss(HOUSE, ATTIC, { unit: '5-2' }), 'Study is left without a room unit.');
});

test('no room is left with neither a unit nor a name', () => {
  const nameless = zone({ zone: 5, name: null, unit: '5-1' });
  const all = { ...HOUSE, zones: new Map([...HOUSE.zones, [5, nameless]]) };
  assert.equal(unitError(all, ATTIC, ''), null);
  assert.equal(unitError(all, ATTIC, '5-2'), null, 'the Study keeps its name');
  assert.match(unitError(all, nameless, '') ?? '', /needs a name/);
  assert.equal(unitError(all, nameless, '5-1'), null, 'its own unit');
  assert.equal(
    unitError(all, ATTIC, '5-1'),
    'Zone 6 would be left with neither a unit nor a name: give it a name first.',
  );
});

test('a unit in no room goes to a room without one, or to a new one', () => {
  assert.deepEqual(roomsWithoutUnit(HOUSE), [ATTIC]);
  assert.equal(freeZone(HOUSE), 3);
  const served = house([HALL], [device('root', { kind: 'coordinator', channels: channels(1, 0) })]);
  assert.equal(freeZone(served), 2, 'a zone some channel serves is none to give');
  const full = Array.from({ length: ZONES }, (_, k) => zone({ zone: k }));
  assert.equal(freeZone(house(full, [])), null);
  const early = { ...HOUSE, confirming: { zones: new Set<number>(), devices: new Set<string>(), clocks: 0 } };
  assert.equal(freeZone(early), null, 'not all rooms were told yet');
});
