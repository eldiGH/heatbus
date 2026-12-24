import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type BoardNode, below, freeWords, hasFree, infra, keyOf, placesOf, runs } from './infra.ts';
import type { Board } from './messages.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';

const TAKES = { room_unit: 0xff, uplink_slave: 0xff, uplink_master: 0xff, actuator_out: 0 };
const ROOT: Board = {
  type: 'board',
  path: 'root',
  ports: ['room_unit', 'uplink_master', 'room_unit', 'unconfigured', 'actuator_out', 'unconfigured', 'uplink_slave'],
  takes: TAKES,
  uplink: null,
  minOpen: 0,
};
const CHILD: Board = {
  type: 'board',
  path: '2',
  ports: ['room_unit', 'unconfigured', 'room_unit', 'unconfigured', 'unconfigured', 'uplink_slave'],
  takes: TAKES,
  uplink: 6,
  minOpen: 0,
};

/** A root with a room's unit on port 1, a coordinator on port 2 and nothing on port 3, which is set up for a unit;
 * the coordinator with a unit in no room on its port 1 and a room on its port 3 whose unit is not held. */
const HOUSE: House = {
  ...EMPTY,
  devices: new Map(
    [
      device('root', { kind: 'coordinator' }),
      device('1'),
      device('2', { kind: 'coordinator', errors: ['port_fault'] }),
      device('2-1', { stale: true }),
    ].map((d) => [d.path, d]),
  ),
  zones: new Map([
    [0, zone({ zone: 0, name: 'Hall', unit: '1' })],
    [1, zone({ zone: 1, name: 'Study', unit: '2-3' })],
  ]),
  boards: new Map([
    ['root', ROOT],
    ['2', CHILD],
  ]),
};

/** The house's wiring, which the root tells. */
function wiring(house = HOUSE): BoardNode {
  const root = infra(house);
  assert.ok(root);
  return root;
}

/** The coordinator on the root's port 2. */
function child(root = wiring()): BoardNode {
  const board = root.ports[1]?.board;
  assert.ok(board);
  return board;
}

test('each port is what is on it, and leads to its room or its device', () => {
  assert.equal(infra(EMPTY), null, 'before the root told of itself');
  const root = wiring();
  assert.equal(root.name, 'Root coordinator');
  assert.deepEqual(
    root.ports.map(({ port, kind, name, of, to }) => [port, kind, name, of, to]),
    [
      [1, 'device', 'Room unit', 'Hall', { view: 'device', path: '1' }],
      [2, 'device', 'Coordinator', null, { view: 'device', path: '2' }],
      [3, 'missing', 'Nothing answers', 'Set up for a room unit', null],
      [4, 'free', 'Free', null, null],
      [5, 'out', 'Actuators', null, null],
      [6, 'free', 'Free', null, null],
      [7, 'free', 'For a parent', null, null],
    ],
  );
  assert.deepEqual(
    child(root).ports.map(({ port, kind, name, of, to }) => [port, kind, name, of, to]),
    [
      [1, 'device', 'Room unit', 'In no room yet', { view: 'device', path: '2-1' }],
      [2, 'free', 'Free', null, null],
      [3, 'missing', 'Nothing answers', 'Study’s room unit is expected here', { view: 'room', zone: 1 }],
      [4, 'free', 'Free', null, null],
      [5, 'free', 'Free', null, null],
      [6, 'up', 'To root coordinator', null, null],
    ],
  );
  assert.equal(root.ports[0]?.board, null, 'a room unit has no ports');
});

// On the bench (24.12.2026) a root called "Bench root" was "To bench root" on its child's port.
test('a named coordinator is called by its name, as it is written', () => {
  const devices = new Map(HOUSE.devices);
  devices.set('root', device('root', { kind: 'coordinator', name: 'Cellar' }));
  devices.set('2', device('2', { kind: 'coordinator', name: 'Upper floor' }));
  const root = wiring({ ...HOUSE, devices });
  assert.deepEqual([root.name, root.ports[1]?.name], ['Cellar', 'Upper floor']);
  assert.equal(child(root).ports.find(({ kind }) => kind === 'up')?.name, 'To Cellar');
});

test('a coordinator that tells no ports shows those with a device', () => {
  const root = wiring({ ...HOUSE, boards: new Map() });
  assert.deepEqual(
    root.ports.map(({ port, kind }) => [port, kind]),
    [
      [1, 'device'],
      [2, 'device'],
    ],
  );
  assert.equal(hasFree(root), false);
});

test('what hangs under a coordinator is counted, with what is not well', () => {
  // The root: a unit, the coordinator with its error, and a port that misses its device; below that a silent unit
  // and a room without its unit.
  assert.deepEqual(below(wiring()), { devices: 3, unwell: 4 });
  assert.deepEqual(below(child()), { devices: 1, unwell: 2 });
  // Review, 23.12.2026: a unit in no room that answers was not counted, so a folded coordinator looked well.
  const answers = new Map([...HOUSE.devices, ['2-1', device('2-1')]]);
  assert.deepEqual(below(child(wiring({ ...HOUSE, devices: answers }))), { devices: 1, unwell: 2 });
});

test('free ports fold into runs, each run by itself', () => {
  const { ports } = child();
  const keys = (folded: boolean) => runs(ports, folded).map(keyOf);
  assert.deepEqual(keys(false), ['1', '2', '3', '4', '5', '6']);
  assert.deepEqual(keys(true), ['1', 'free2', '3', 'free4', '6']);
  assert.deepEqual(
    runs(ports, true).flatMap((entry) => ('free' in entry ? [freeWords(entry.free)] : [])),
    ['Port 2 free', 'Ports 4–5 free'],
  );
  assert.equal(hasFree(wiring()), true);
});

test('the lines stand in the order they show, each with what hangs under it', () => {
  const places = (folded: boolean, collapsed: string[]) =>
    [...placesOf(wiring(), folded, new Set(collapsed))].map(([key, { at, lines }]) => [key, at, lines]);
  assert.deepEqual(places(true, []), [
    ['root/1', 0, 1],
    ['root/2', 1, 6],
    ['2/1', 2, 1],
    ['2/free2', 3, 1],
    ['2/3', 4, 1],
    ['2/free4', 5, 1],
    ['2/6', 6, 1],
    ['root/3', 7, 1],
    ['root/free4', 8, 1],
    ['root/5', 9, 1],
    ['root/free6', 10, 1],
  ]);
  assert.deepEqual(
    places(true, ['2']).map(([key]) => key),
    ['root/1', 'root/2', 'root/3', 'root/free4', 'root/5', 'root/free6'],
  );
  assert.equal(places(false, []).length, 13);
});
