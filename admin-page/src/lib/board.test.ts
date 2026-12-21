import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  HELD_MS,
  Holds,
  boardForm,
  boardSettings,
  boardTaken,
  cutOff,
  isUplink,
  modeChoices,
  modeOf,
} from './board.ts';
import { encode } from './control.ts';
import type { Board } from './messages.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';

const BOARD: Board = {
  type: 'board',
  path: '2',
  ports: ['room_unit', 'uplink_master', 'uplink_slave', 'unconfigured'],
  takes: { room_unit: 0b1011, uplink_slave: 0b1100, uplink_master: 0b1011, actuator_out: 0 },
  uplink: 3,
  minOpen: 30.5,
};
const FORM = boardForm(BOARD);

/** A house with a unit on the board's port 1 and a coordinator on its port 2. */
function house(path: string): House {
  const at = (port: number) => (path === 'root' ? String(port) : `${path}-${port}`);
  const devices = [device(at(1)), device(at(2), { kind: 'coordinator' })];
  return {
    ...EMPTY,
    devices: new Map(devices.map((d) => [d.path, d])),
    zones: new Map([[0, zone({ name: 'Hall', unit: at(1) })]]),
  };
}

test('only what changed is in the message', () => {
  assert.deepEqual(FORM, {
    minOpen: '30.5',
    port_1: 'room_unit',
    port_2: 'uplink_master',
    port_3: 'uplink_slave',
    port_4: 'unconfigured',
  });
  assert.equal(
    encode(4, boardSettings('2', { minOpen: '42,5', port_4: 'room_unit' })),
    '{"type":"board_settings","path":"2","port_4":"room_unit","min_open":42.5,"id":4}',
  );
  assert.deepEqual(boardSettings('root', { minOpen: '' }), { type: 'board_settings', path: 'root', min_open: 0 });
  assert.deepEqual(boardSettings('root', { port_1: 'unconfigured' }), {
    type: 'board_settings',
    path: 'root',
    port_1: 'unconfigured',
  });
});

test('a length is held as the board tells it back', () => {
  assert.equal(boardTaken({ ...FORM, minOpen: ' 42,50' }).minOpen, ' 42,50', 'no length, and not to be saved');
  assert.equal(boardTaken({ ...FORM, minOpen: ' 42,0' }).minOpen, '42');
  assert.equal(boardTaken({ ...FORM, minOpen: '0' }).minOpen, '');
  assert.equal(boardForm({ ...BOARD, minOpen: 0 }).minOpen, '');
});

test('a port is offered what it can take, and never a second line to the parent', () => {
  const offered = (board: Board, port: number, answers = false) =>
    modeChoices(board, port, board.ports[port - 1] ?? null, answers).map(([mode]) => mode);
  assert.deepEqual(offered(BOARD, 1), ['unconfigured', 'room_unit', 'uplink_master']);
  assert.deepEqual(offered(BOARD, 4), ['unconfigured', 'room_unit', 'uplink_master']);
  assert.deepEqual(offered({ ...BOARD, uplink: null }, 4), [
    'unconfigured',
    'room_unit',
    'uplink_master',
    'uplink_slave',
  ]);
  assert.deepEqual(offered({ ...BOARD, ports: [null] }, 1)[0], '', 'a mode of a newer build');
  // On the bench, 21.12.2026: K2 found its unit again at once, and the port never showed as not set.
  assert.deepEqual(offered(BOARD, 1, true), ['room_unit', 'uplink_master']);
  assert.ok(offered({ ...BOARD, path: 'root' }, 1, true).includes('unconfigured'), 'the root finds none by itself');
  assert.deepEqual([isUplink(BOARD, 3), isUplink(BOARD, 4)], [true, false]);
  assert.deepEqual([modeOf('room_unit'), modeOf(''), modeOf('toString')], ['room_unit', null, null]);
});

test('what a port set to something else cuts off is said', () => {
  const lost = (path: string, change: object) => cutOff(house(path), { ...BOARD, path }, { ...FORM, ...change });
  assert.deepEqual(lost('2', {}), []);
  assert.deepEqual(lost('2', { port_1: 'uplink_master', port_2: 'room_unit' }), [
    'Port 1 loses Hall’s room unit.',
    'Port 2 loses the coordinator, and everything below it.',
  ]);
  assert.deepEqual(lost('2', { port_1: 'unconfigured' }), [], 'found again by itself');
  assert.deepEqual(lost('root', { port_1: 'unconfigured' }), ['Port 1 loses Hall’s room unit.']);
  assert.deepEqual(lost('2', { port_4: 'room_unit' }), [], 'nothing was there');
});

test('a change counts once the board shows it', async () => {
  const timers: { ms: number; f: () => void }[] = [];
  const holds = new Holds({
    after: (ms, f) => {
      const timer = { ms, f };
      timers.push(timer);
      return () => {
        timers.splice(timers.indexOf(timer), 1);
      };
    },
  });
  holds.feed(FORM);
  const done = { kind: 'done' } as const;
  const change = { minOpen: '42' };
  const refused = { kind: 'refused', reason: 'unreachable' } as const;
  assert.equal(await holds.seen(change, refused), refused);
  const waiting = holds.seen(change, done);
  holds.feed({ ...FORM, port_4: 'room_unit' });
  assert.equal(timers.length, 1, 'another change is not it');
  holds.feed({ ...FORM, ...change });
  assert.equal((await waiting).kind, 'done');
  assert.equal(timers.length, 0);
  assert.equal((await holds.seen(change, done)).kind, 'done', 'shown before the result came');

  const never = holds.seen({ minOpen: '50' }, done);
  assert.equal(timers[0]?.ms, HELD_MS);
  timers[0].f();
  assert.deepEqual(await never, { kind: 'refused', reason: 'not_seen' });
});
