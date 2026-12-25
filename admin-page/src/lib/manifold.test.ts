import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  byHand,
  handState,
  handWords,
  type ManifoldForm,
  chooseRoom,
  chooseType,
  lengthError,
  lengthsWrong,
  followers,
  loopsOf,
  loopsState,
  manifoldCommands,
  manifoldForm,
  manifoldLosses,
  manifoldTaken,
  maskWords,
  reliesOn,
  roomChoices,
  roomLoops,
  roomsOn,
  typeChoices,
  typeLength,
} from './manifold.ts';
import { clock } from './time.ts';
import type { Channel, Zone } from './messages.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';

/** Channels, each in the zone given. */
function channels(...zones: (number | null)[]): Channel[] {
  return zones.map((k) => ({ zone: k, nc: false, valve: 'open', feed: 'off', turn: null, test: null }));
}

const HALL = zone({
  zone: 0,
  name: 'Hall',
  unit: '1',
  board: 'root',
  channels: 0b11,
  nc: 0b10,
  lengths: new Map([[0, 82.5]]),
});
const STUDY = zone({ zone: 1, name: 'Study', unit: '5-2', board: '5', channels: 0b10 });
const ATTIC = zone({ zone: 2, name: 'Attic', unit: null });
const HOUSE: House = {
  ...EMPTY,
  confirming: null,
  actuators: 'normally_open',
  zones: new Map([HALL, STUDY, ATTIC].map((z) => [z.zone, z])),
  devices: new Map(
    [
      device('root', { kind: 'coordinator', channels: channels(0, 0, 7, null) }),
      device('5', { kind: 'coordinator', channels: channels(null, 1) }),
    ].map((d) => [d.path, d]),
  ),
  boards: new Map([['root', { type: 'board', path: 'root', ports: [], takes: takes(), uplink: null, minOpen: 30.5 }]]),
};

function takes() {
  return { room_unit: 0, uplink_slave: 0, uplink_master: 0, actuator_out: 0 };
}

function formOf(house: House = HOUSE, path = 'root'): ManifoldForm {
  const form = manifoldForm(house, path);
  assert.ok(form);
  return form;
}

test('a manifold is its channels’ rooms, types and lengths, and its own least length', () => {
  assert.deepEqual(formOf(), {
    minOpen: '30.5',
    room_0: 0,
    type_0: 'house',
    length_0: '82.5',
    room_1: 0,
    type_1: 'normally_closed',
    length_1: '',
    // A zone the feed tells nothing of: the board's channel does.
    room_2: 7,
    type_2: 'house',
    length_2: '',
    room_3: null,
    type_3: 'house',
    length_3: '',
  });
  assert.deepEqual(roomsOn(formOf()), [0, 7]);
  assert.equal(formOf({ ...HOUSE, boards: new Map() }).minOpen, '');
  const early = { zones: new Set<number>(), devices: new Set<string>(), clocks: 0 };
  assert.equal(manifoldForm({ ...HOUSE, confirming: early }, 'root'), null, 'not all rooms were told yet');
  assert.equal(manifoldForm(HOUSE, '9'), null);
});

test('a room’s channels are its own message’s, not what the board told before it', () => {
  const zones = new Map([...HOUSE.zones, [0, { ...HALL, channels: 0b1000, nc: 0 }] as [number, Zone]]);
  const form = formOf({ ...HOUSE, zones });
  assert.deepEqual([form.room_0, form.room_1, form.room_3], [null, null, 0]);
});

test('a length is metres to a tenth, a comma or a point, and held as the root tells it back', () => {
  for (const good of ['', ' ', '0', '82.5', '82,5', ' 100 ', '1000']) assert.equal(lengthError(good), null, good);
  for (const bad of ['-1', '82.55', '1000.1', '9999', 'far', '1e2', '.', '1.2.3']) {
    assert.match(lengthError(bad) ?? '', /metres/, bad);
  }
  const taken = manifoldTaken({ ...formOf(), minOpen: '0', length_0: ' 82,0', length_1: 'far', length_2: '0' });
  assert.deepEqual([taken.minOpen, taken.length_0, taken.length_1, taken.length_2], ['', '82', 'far', '']);
  assert.equal(manifoldTaken({ ...formOf(), room_0: null }).length_0, '', 'the root forgets that of one not in use');
  assert.equal(manifoldTaken({ ...formOf(), minOpen: 'far' }).minOpen, 'far');
});

test('a channel keeps its actuators and its loop from room to room', () => {
  assert.deepEqual(chooseRoom(1, 2), { room_1: 2 });
  assert.deepEqual(chooseRoom(1, null), { room_1: null, type_1: 'house' });
  assert.deepEqual(
    [chooseType(3, 'normally_closed'), typeLength(2, '7')],
    [{ type_3: 'normally_closed' }, { length_2: '7' }],
  );
  const form = { ...formOf(), length_1: 'far' };
  assert.ok(lengthsWrong(form));
  assert.ok(!lengthsWrong({ ...form, room_1: null }), 'one not in use counts for nothing');
});

test('a channel’s own type stays as it is when the house’s changes, and one as the house follows it', () => {
  const house: House = { ...HOUSE, actuators: 'normally_closed' };
  const form = formOf(house);
  assert.deepEqual([form.type_0, form.type_1], ['house', 'normally_closed']);
  assert.equal(form.type_2, 'normally_open', 'the board tells that it is not NC');
  assert.deepEqual(manifoldCommands(HOUSE, 'root', { type_0: 'normally_open' }), [
    {
      type: 'zone_settings',
      zone: 0,
      board: 'root',
      channels: 0b11,
      channels_nc: 0b10,
      channels_no: 0b01,
      lengths: '82.5 0',
    },
  ]);
  assert.deepEqual(
    typeChoices('normally_closed').map(([, words]) => words),
    ['Default (normally closed)', 'Normally open', 'Normally closed'],
  );
  assert.equal(typeChoices(null)[0]?.[1], 'Default', 'the house’s not told yet');
});

test('the channels as the house are told by coordinator, before its type is changed', () => {
  assert.deepEqual(followers(HOUSE), [
    { board: 'root', name: 'The root coordinator', count: 2, rooms: ['Hall, channel 1', 'Zone 8, channel 3'] },
    { board: '5', name: 'The coordinator on port 5', count: 1, rooms: ['Study, channel 2'] },
  ]);
  const loft = device('5', { kind: 'coordinator', channels: channels(null, 1), name: 'loft' });
  const named = new Map([...HOUSE.devices, ['5', loft]]);
  assert.equal(followers({ ...HOUSE, devices: named })[1]?.name, 'loft', 'a name as it is written');
  const own = new Map([[0, { ...HALL, no: 0b01 }] as [number, Zone]]);
  assert.deepEqual(followers({ ...HOUSE, zones: own, devices: new Map() }), [], 'each has its own type');
});

test('a channel whose room is regulated on another coordinator says so', () => {
  assert.equal(reliesOn(HOUSE, STUDY, '5'), null);
  assert.equal(reliesOn(HOUSE, { ...STUDY, board: 'root' }, 'root'), 'Regulated by the coordinator on port 5');
  assert.equal(reliesOn(HOUSE, ATTIC, 'root'), null, 'no room unit');
  const devices = new Map(HOUSE.devices).set('5', device('5', { kind: 'coordinator', name: 'Upstairs' }));
  assert.equal(reliesOn({ ...HOUSE, devices }, { ...STUDY, board: 'root' }, 'root'), 'Regulated by Upstairs');
});

test('a room’s loops are counted together, and one not known is said', () => {
  const lengths = (change: Partial<ManifoldForm>) =>
    roomLoops(Object.assign(formOf(), change)).map(({ channels, length }) => [channels, length]);
  assert.deepEqual(lengths({}), [
    ['Channels 1 and 2', '82.5\u00a0m without channel 2'],
    ['Channel 3', 'Length not known'],
  ]);
  assert.deepEqual(lengths({ length_1: '0,2', length_2: 'far' })[0], ['Channels 1 and 2', '82.7\u00a0m']);
  assert.deepEqual(lengths({ length_0: '0.1', length_1: '0.2' })[0]?.[1], '0.3\u00a0m');
  assert.deepEqual(lengths({ length_1: '0' })[0]?.[1], '82.5\u00a0m without channel 2');
  const three = { room_2: 0, length_0: '', length_1: '20' };
  assert.deepEqual(lengths(three), [['Channels 1, 2 and 3', '20\u00a0m without channels 1 and 3']]);
});

test('a save is a message a room it changes, and the board’s own last', () => {
  const commands = (change: Partial<ManifoldForm>, path = 'root') => manifoldCommands(HOUSE, path, change);
  const zoned = (zone: number, channels: number, nc: number, more = {}) => ({
    type: 'zone_settings',
    zone,
    board: 'root',
    channels,
    channels_nc: nc,
    channels_no: 0,
    ...more,
  });
  assert.deepEqual(commands({}), []);
  assert.deepEqual(commands({ type_0: 'normally_closed' }), [zoned(0, 0b11, 0b11, { lengths: '82.5 0' })]);
  assert.deepEqual(commands({ room_1: 2 }), [zoned(2, 0b10, 0b10)], 'the root takes it from the Hall itself');
  assert.deepEqual(commands({ room_1: null, type_1: 'house' }), [zoned(0, 0b01, 0, { lengths: '82.5' })]);
  assert.deepEqual(commands({ room_2: null }), [zoned(7, 0, 0)], 'one the feed tells nothing of');
  assert.deepEqual(commands({ room_3: 1, length_3: '61,5' }), [zoned(1, 0b1000, 0, { lengths: '61.5' })], 'comes here');
  assert.deepEqual(commands({ length_0: '', minOpen: '' }), [
    zoned(0, 0b11, 0b10, { lengths: '0 0' }),
    { type: 'board_settings', path: 'root', min_open: 0 },
  ]);
  // Changed over: each message's channels are the room's in the end.
  assert.deepEqual(commands({ room_1: 7, room_2: 0, type_1: 'house' }), [
    zoned(7, 0b10, 0),
    zoned(0, 0b101, 0, { lengths: '82.5 0' }),
  ]);
  // A channel that one room lets go of before the other takes it brings its length all the same.
  const lengths = new Map([[1, 40]]);
  const both = new Map([...HOUSE.zones, [0, { ...HALL, channels: 1, nc: 0 }], [2, { ...ATTIC, channels: 2, lengths }]]);
  assert.deepEqual(manifoldCommands({ ...HOUSE, zones: both }, 'root', { room_0: 2, room_1: 0 }), [
    zoned(2, 0b01, 0, { lengths: '82.5' }),
    zoned(0, 0b10, 0, { lengths: '40' }),
  ]);
});

test('what the rooms lose is said before it is saved', () => {
  const lost = (change: Pick<ManifoldForm, `room_${number}`>) =>
    manifoldLosses(HOUSE, 'root', { ...formOf(), ...change });
  assert.deepEqual(lost({}), []);
  assert.deepEqual(lost({ room_1: 2 }), [], 'the Hall has another');
  assert.deepEqual(lost({ room_0: null, room_1: 1 }), [
    'Hall is left without a channel: nothing heats it.',
    'Study leaves the coordinator on port 5: it no longer has channel 2 there.',
  ]);
});

test('the rooms to choose from say which are on another coordinator', () => {
  assert.deepEqual(roomChoices(HOUSE, 'root', 7), [
    ['', 'Not in use'],
    ['0', 'Hall'],
    ['1', 'Study, now on the coordinator on port 5'],
    ['2', 'Attic'],
    ['7', 'Zone 8'],
  ]);
});

test('a room’s page says where its loops are, and leads to where they are set', () => {
  assert.deepEqual(loopsOf(HOUSE, HALL), {
    board: 'root',
    name: 'Floor loops',
    sub: 'Channels 1 and 2 on the manifold of the root coordinator, 82.5\u00a0m without channel 2',
  });
  assert.deepEqual(loopsOf(HOUSE, { ...STUDY, channels: 0 }).board, '5', 'its unit’s coordinator');
  assert.equal(loopsOf(HOUSE, ATTIC).board, 'root');
  assert.equal(loopsOf(HOUSE, STUDY).sub, 'Channel 2 on the manifold of the coordinator on port 5, length not known');
  assert.equal(maskWords(0x8000_0003), 'channels 1, 2 and 32');
});

test('a room’s page knows which of its loops are opened or closed by hand, and says until when', () => {
  const until = 600_000;
  const at = (tested: readonly number[], mask: number, stale = false, valve: Channel['valve'] = 'closed') => {
    const test = { until, room: tested.length > 1 };
    const board = channels(0, 0, 0).map((channel, k) => (tested.includes(k) ? { ...channel, valve, test } : channel));
    const root = device('root', { kind: 'coordinator', stale, channels: board });
    const house = { ...HOUSE, devices: new Map([['root', root]]) };
    const hall = { ...HALL, channels: mask };
    return [byHand(house, hall)?.until ?? null, handWords(house, hall), handState(house, hall)];
  };
  const when = `by hand until ${clock(until)}`;
  assert.deepEqual(at([1], 0b11), [until, `Channel 2 is closed ${when}`, null]);
  assert.deepEqual(at([0, 1], 0b11), [until, `Its loops are closed ${when}`, false]);
  assert.deepEqual(at([1], 0b10, false, 'open'), [until, `Its loop is opened ${when}`, true]);
  assert.deepEqual(at([1], 0b01), [null, null, null], 'another room’s');
  assert.deepEqual(at([1], 0b10, true), [null, null, null], 'not known now');
});

test('a room’s page says whether its loops are open', () => {
  const with_ = (...valves: Channel['valve'][]) => {
    const root = device('root', {
      kind: 'coordinator',
      channels: valves.map((valve) => ({ zone: 0, nc: false, valve, feed: 'off', turn: null, test: null })),
    });
    return loopsState({ ...HOUSE, devices: new Map([['root', root]]) }, HALL);
  };
  assert.deepEqual(with_('open', 'open'), { words: 'All open', open: true });
  assert.deepEqual(with_('closed', 'closed'), { words: 'All closed', open: false });
  assert.deepEqual(with_('open', 'closed'), { words: '1 of 2 open', open: true });
  assert.deepEqual(with_('kept_open', 'closed'), { words: '1 of 2 open', open: true });
  assert.deepEqual(with_('kept_open', 'kept_open'), {
    words: 'Kept open, though the room asks for no heat',
    open: true,
  });
  assert.deepEqual(loopsState(HOUSE, { ...HALL, channels: 0b1 }), { words: 'Open', open: true });
  assert.equal(loopsState(HOUSE, { ...HALL, channels: 0 }), null, 'no loops');
  assert.equal(loopsState({ ...HOUSE, devices: new Map() }, HALL), null, 'a board that tells no channels');
  // Review, 23.12.2026: a coordinator that does not answer had its last copy said as now.
  const silent = device('root', { kind: 'coordinator', stale: true, channels: channels(0, 0) });
  assert.equal(loopsState({ ...HOUSE, devices: new Map([['root', silent]]) }, HALL), null);
});
