import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  type BoardForm,
  HELD_MS,
  Holds,
  boardForm,
  boardName,
  boardSettings,
  cutOff,
  isUplink,
  modeChoices,
  modeOf,
  nameTold,
  naming,
  portsOf,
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
    port_1: 'room_unit',
    port_2: 'uplink_master',
    port_3: 'uplink_slave',
    port_4: 'unconfigured',
  });
  assert.equal(
    encode(4, boardSettings('2', { port_4: 'room_unit' })),
    '{"type":"board_settings","path":"2","port_4":"room_unit","id":4}',
  );
  assert.deepEqual(boardSettings('root', { port_1: 'unconfigured' }), {
    type: 'board_settings',
    path: 'root',
    port_1: 'unconfigured',
  });
});

test('every port says what is on it, or what it waits for', () => {
  const boards = new Map([
    ['2', { ...BOARD, ports: [...BOARD.ports, 'room_unit', 'uplink_master'] as Board['ports'] }],
  ]);
  const devices = new Map([...house('2').devices, ['root', device('root', { kind: 'coordinator' })]]);
  const all = { ...house('2'), devices, boards };
  const rows = portsOf(all, '2').map(({ port, device, name, sub }) => [port, device?.path, name, sub]);
  assert.deepEqual(rows, [
    [1, '2-1', 'Hall', 'Room unit, heating, to 21.5°'],
    [2, '2-2', 'Coordinator', 'Answers'],
    [3, 'root', 'Root coordinator', 'Its parent: the line it is reached by'],
    [4, undefined, 'Nothing found', null],
    [5, undefined, 'Nothing answers', 'Set up for a room unit'],
    [6, undefined, 'Nothing answers', 'Set up for a coordinator'],
  ]);
  const first = (change: Partial<House>) => {
    const row = portsOf({ ...all, ...change }, '2')[0];
    return [row?.name, row?.sub];
  };
  assert.deepEqual(first({ zones: new Map() }), ['Room unit', 'In no room yet: choose its room']);
  assert.deepEqual(first({ devices: new Map() }), ['Hall', 'Its room unit is not found here']);
  const silent = new Map([['2-1', device('2-1', { stale: true })]]);
  assert.deepEqual(first({ devices: silent }), ['Hall', 'Does not answer']);
  const alone = new Map([['root', { ...BOARD, path: 'root', uplink: null }]]);
  assert.equal(portsOf({ ...house('root'), boards: alone }, 'root')[2]?.device, undefined, 'the root has no parent');
  const old = portsOf(house('2'), '2').map(({ port }) => port);
  assert.deepEqual(old, [1, 2], 'a coordinator that tells no ports: those with a device');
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
  const holds = new Holds<BoardForm>({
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
  const change = { port_4: 'uplink_master' } as const;
  const refused = { kind: 'refused', reason: 'unreachable' } as const;
  assert.equal(await holds.seen(change, refused), refused);
  const waiting = holds.seen(change, done);
  holds.feed({ ...FORM, port_1: 'unconfigured' });
  assert.equal(timers.length, 1, 'another change is not it');
  holds.feed({ ...FORM, ...change });
  assert.equal((await waiting).kind, 'done');
  assert.equal(timers.length, 0);
  assert.equal((await holds.seen(change, done)).kind, 'done', 'shown before the result came');

  const never = holds.seen({ port_4: 'unconfigured' }, done);
  assert.equal(timers[0]?.ms, HELD_MS);
  timers[0].f();
  assert.deepEqual(await never, { kind: 'refused', reason: 'not_seen' });
});

test('a coordinator’s name is sent as its bytes, and saved only where it is another the root takes', () => {
  const sent = boardName('2-1', ' Piętro ');
  assert.equal(sent.path, '2-1');
  const bytes = Uint8Array.from(atob(sent.name ?? ''), (c) => c.charCodeAt(0));
  assert.equal(bytes.length, 24);
  assert.equal(new TextDecoder().decode(bytes).replace(/\0+$/, ''), 'Piętro');
  assert.deepEqual(
    [...Uint8Array.from(atob(boardName('root', '').name ?? ''), (c) => c.charCodeAt(0))],
    Array(24).fill(0),
  );
  assert.deepEqual(naming(null, ''), { fault: null, changed: false });
  assert.deepEqual(naming('Parter', ' Parter '), { fault: null, changed: false });
  assert.deepEqual(naming('Parter', ''), { fault: null, changed: true }, 'taken away');
  assert.equal(naming(null, 'x'.repeat(25)).fault?.startsWith('Too long'), true);
});

// The review of 24.12.2026: the field let go of what was typed whenever it came to the root's name, so a space
// typed after "Cellar" went at once, and "Cellar 2" could not be typed on.
test('a name’s field follows the root again only once the root tells what was saved', () => {
  assert.equal(nameTold(null, 'Cellar'), false, 'typed, nothing saved: “Cellar ” stays as typed');
  assert.equal(nameTold('Cellar 2', 'Cellar'), false, 'saved, the root not there yet');
  assert.equal(nameTold('Cellar 2', 'Cellar 2'), true);
  assert.equal(nameTold('', null), true, 'a name taken away');
});
