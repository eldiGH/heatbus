import assert from 'node:assert/strict';
import { test } from 'node:test';

import { encode } from './control.ts';
import type { Channel, Device, Zone } from './messages.ts';
import {
  DUTY,
  ZONES,
  freeZone,
  placeForm,
  placeSettings,
  removal,
  roomsWithoutUnit,
  unitChoices,
  unitError,
  unitLoss,
  vacancyWords,
} from './place.ts';
import { encodeLayout } from './layout.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';
import { BLANK, weekCommand } from './week.ts';

/** Channels, each in the zone given. */
function channels(...zones: (number | null)[]): Channel[] {
  return zones.map((k) => ({ zone: k, nc: false, valve: 'open', feed: 'off', turn: null, test: null }));
}

function house(zones: Zone[], devices: Device[]): House {
  return {
    ...EMPTY,
    zones: new Map(zones.map((z) => [z.zone, z])),
    devices: new Map(devices.map((d) => [d.path, d])),
  };
}

const HALL = zone({ zone: 0, name: 'Hall', unit: '1', board: 'root', channels: 0b11, nc: 0b10 });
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
  assert.deepEqual(
    [placeForm(HALL), placeForm(ATTIC)],
    [
      { unit: '1', share: 30 },
      { unit: '', share: 30 },
    ],
  );
  assert.equal(
    encode(4, placeSettings(3, { unit: '5-1' })),
    '{"type":"zone_settings","zone":3,"unit":"5-1","control":"room_unit","id":4}',
  );
  assert.deepEqual(placeSettings(3, { unit: '' }), {
    type: 'zone_settings',
    zone: 3,
    unit: null,
    control: 'room_unit',
  });
});

test('a duty cycle takes the unit away and sets its share', () => {
  const hallway = { ...ATTIC, control: 'duty_cycle' as const, share: 45 };
  assert.deepEqual(placeForm(hallway), { unit: DUTY, share: 45 });
  assert.equal(placeForm({ ...hallway, unit: '1' }).unit, '1', 'a unit wins');
  assert.deepEqual(placeSettings(3, { unit: DUTY, share: 45 }), {
    type: 'zone_settings',
    zone: 3,
    unit: null,
    control: 'duty_cycle',
    share: 45,
  });
  assert.match(unitError(HOUSE, { ...HALL, name: null }, DUTY) ?? '', /needs a name/);
});

test('the units to choose from say whose they are', () => {
  assert.deepEqual(unitChoices(HOUSE, HALL, '1'), [
    ['1', 'Port 1'],
    ['5-1', 'Port 5.1, in no room'],
    ['5-2', 'Port 5.2, Study’s'],
    [DUTY, 'Duty cycle'],
    ['', 'Not chosen yet'],
  ]);
  assert.deepEqual(unitChoices(HOUSE, HALL, '3').at(-3), ['3', 'Port 3, not found there']);
});

test('what another room loses is said before it is saved', () => {
  assert.equal(unitLoss(HOUSE, HALL, placeForm(HALL)), null);
  assert.equal(unitLoss(HOUSE, ATTIC, placeForm(ATTIC)), null, 'no unit is nobody’s');
  assert.equal(unitLoss(HOUSE, ATTIC, { unit: '5-2', share: 30 }), 'Study is left without a room unit.');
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
  assert.deepEqual(roomsWithoutUnit(HOUSE), [{ zone: ATTIC, lost: false }]);
  const hallway = zone({ zone: 1, name: 'Hallway', unit: null, control: 'duty_cycle' });
  const both = roomsWithoutUnit(house([hallway, ATTIC], []));
  assert.deepEqual(both.map(vacancyWords), ['Attic', 'Hallway, now on a duty cycle']);
  assert.equal(freeZone(HOUSE), 3);
  const served = house([HALL], [device('root', { kind: 'coordinator', channels: channels(1, 0) })]);
  assert.equal(freeZone(served), 2, 'a zone some channel serves is none to give');
  const full = Array.from({ length: ZONES }, (_, k) => zone({ zone: k }));
  assert.equal(freeZone(house(full, [])), null);
  const early = { ...HOUSE, confirming: { zones: new Set<number>(), devices: new Set<string>(), clocks: 0 } };
  assert.equal(freeZone(early), null, 'not all rooms were told yet');
});

test('the units in no room, the rooms they can go to, and a room taken out of use', () => {
  const moved = house([HALL, STUDY, ATTIC], [device('root', { kind: 'coordinator' }), device('1'), device('2')]);
  const [first, second] = roomsWithoutUnit(moved);
  assert.deepEqual(
    [first, second],
    [
      { zone: STUDY, lost: true },
      { zone: ATTIC, lost: false },
    ],
  );
  assert.equal(first && vacancyWords(first), 'Study, whose unit is not found');
  assert.equal(second && vacancyWords(second), 'Attic');
});

test('a room removed leaves nothing for the next room of its number', () => {
  // Review, 23.12.2026: its week and its group stayed with the number, and the next room added had both.
  const grouped: House = { ...HOUSE, layout: [{ name: 'Upstairs', zones: [STUDY.zone, ATTIC.zone] }] };
  const [week, layout, gone, ...rest] = removal(grouped, STUDY);
  assert.deepEqual(rest, []);
  assert.deepEqual(week, weekCommand(STUDY.zone, BLANK));
  assert.deepEqual(layout, {
    type: 'layout',
    layout: encodeLayout([{ name: 'Upstairs', zones: [ATTIC.zone] }]),
  });
  assert.ok(gone?.type === 'zone_settings');
  assert.deepEqual(
    [gone.zone, gone.unit, gone.board, gone.channels, gone.lengths, gone.min, gone.normal, gone.control, gone.share],
    [1, null, '5', 0, '', 'default', 'default', 'default', 'default'],
  );
  assert.equal(atob(gone.name ?? 'x'), '\0'.repeat(24), 'no name');
  assert.deepEqual(
    removal(HOUSE, STUDY).map((command) => command.type),
    ['week', 'zone_settings'],
    'in no group: the groups are left alone',
  );
  // A zone's number would go on following a shared week, whoever has it next.
  const weeks = [{ name: 'Nights', shape: 0, rooms: [STUDY.zone] }, ...Array.from({ length: 7 }, () => null)];
  assert.deepEqual(removal({ ...HOUSE, weeks }, STUDY)[0], { type: 'follow', zone: STUDY.zone, week: null });
});
