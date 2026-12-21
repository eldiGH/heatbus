import assert from 'node:assert/strict';
import { test } from 'node:test';

import { encode } from './control.ts';
import type { Channel, Device, Zone } from './messages.ts';
import {
  ZONES,
  boardChoices,
  channelChoices,
  chooseBoard,
  chooseChannel,
  chooseType,
  freeZone,
  loopsError,
  losses,
  placeForm,
  placeSettings,
  placeTaken,
  roomsWithoutUnit,
  typeOf,
  unitChoices,
  unitError,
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

test('where a room is, and only what changed of it in the message', () => {
  const form = placeForm(HALL);
  assert.deepEqual(form, { unit: '1', board: 'root', channels: 3, other: 2, loops: '82.5' });
  assert.deepEqual(placeForm(ATTIC), { unit: '', board: 'root', channels: 0, other: 0, loops: '' });
  assert.equal(encode(4, placeSettings(3, { unit: '5-1' })), '{"type":"zone_settings","zone":3,"unit":"5-1","id":4}');
  const all = placeSettings(3, { unit: '', board: '5', channels: 6, other: 4, loops: '' });
  assert.deepEqual(all, {
    type: 'zone_settings',
    zone: 3,
    unit: null,
    board: '5',
    channels: 6,
    channels_other: 4,
    loops: null,
  });
  assert.equal(placeSettings(3, { loops: '61,5' }).loops, 61.5);
  assert.ok(!('loops' in placeSettings(3, { loops: 'far' })), 'no length is not an unknown one');
});

test('a length is metres to a tenth, a comma or a point', () => {
  for (const good of ['', ' ', '0', '82.5', '82,5', ' 100 ', '1000']) assert.equal(loopsError(good), null, good);
  for (const bad of ['-1', '82.55', '1000.1', '9999', 'far', '1e2', '.', '1.2.3']) {
    assert.match(loopsError(bad) ?? '', /metres/, bad);
  }
  assert.equal(placeTaken({ ...placeForm(HALL), loops: ' 82,5' }).loops, '82.5');
  assert.equal(placeTaken({ ...placeForm(HALL), loops: '080' }).loops, '80');
});

test('the units and coordinators to choose from say whose they are', () => {
  assert.deepEqual(unitChoices(HOUSE, HALL, '1'), [
    ['', 'None'],
    ['1', 'Port 1'],
    ['5-1', 'Port 5 › 1, in no room'],
    ['5-2', 'Port 5 › 2, Study’s'],
  ]);
  assert.deepEqual(unitChoices(HOUSE, HALL, '3').at(-1), ['3', 'Port 3, not found there']);
  assert.deepEqual(boardChoices(HOUSE, '5'), [
    ['root', 'Root coordinator'],
    ['5', 'Port 5'],
  ]);
  assert.deepEqual(boardChoices(HOUSE, '6').at(-1), ['6', 'Port 6, not found there']);
});

test('a board’s channels say which are chosen and which another room has', () => {
  assert.deepEqual(channelChoices(HOUSE, HALL, placeForm(HALL)), [
    { channel: 0, chosen: true, taken: null },
    { channel: 1, chosen: true, taken: null },
    { channel: 2, chosen: false, taken: 'Zone 8' },
    { channel: 3, chosen: false, taken: null },
  ]);
  // A board the root does not hold: what the room has there, to the last channel a board can have.
  const lost = channelChoices(HOUSE, HALL, { ...placeForm(HALL), board: '6', channels: 0x8000_0000 });
  assert.deepEqual([lost.length, lost.at(-1)?.chosen], [32, true]);
});

test('a channel is chosen of the house’s type, and may be of the other', () => {
  const form = placeForm(HALL);
  assert.deepEqual(chooseChannel(form, 31, true), { channels: 0x8000_0003, other: 2 });
  assert.deepEqual(chooseChannel(form, 1, false), { channels: 1, other: 0 });
  assert.equal(typeOf(form, 0, 'normally_open'), 'normally_open');
  assert.equal(typeOf(form, 1, 'normally_open'), 'normally_closed');
  assert.equal(typeOf(form, 1, 'normally_closed'), 'normally_open');
  assert.deepEqual(chooseType(form, 0, 'normally_closed', 'normally_open'), { other: 3 });
  assert.deepEqual(chooseType(form, 1, 'normally_open', 'normally_open'), { other: 0 });
  assert.deepEqual(chooseBoard(HALL, '5'), { board: '5', channels: 0, other: 0 });
  assert.deepEqual(chooseBoard(HALL, 'root'), { board: 'root', channels: 3, other: 2 });
});

test('what another room loses is said before it is saved', () => {
  assert.deepEqual(losses(HOUSE, HALL, placeForm(HALL)), []);
  assert.deepEqual(losses(HOUSE, ATTIC, placeForm(ATTIC)), [], 'no unit is nobody’s');
  const form = { ...placeForm(ATTIC), unit: '5-2', channels: 0b111 };
  assert.deepEqual(losses(HOUSE, ATTIC, form), [
    'Study is left without a room unit.',
    'Hall loses channels 1 and 2.',
    'Zone 8 loses channel 3.',
  ]);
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
