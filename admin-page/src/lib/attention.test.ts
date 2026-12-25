import assert from 'node:assert/strict';
import { test } from 'node:test';

import { alarms, attention, deviceTrouble, health, worst, zoneTrouble } from './attention.ts';
import type { Board, Device, Zone } from './messages.ts';
import { BROKER, OWN_CERTIFICATE, device, zone } from './testing.ts';
import { clock } from './time.ts';
import { EMPTY, type House } from './tree.ts';

function house(zones: Zone[], devices: Device[]): House {
  return {
    ...EMPTY,
    zones: new Map(zones.map((z) => [z.zone, z])),
    devices: new Map(devices.map((d) => [d.path, d])),
  };
}

const CLOCK = { utc: 1000, at: 1000 };

test('a room on a duty cycle lacks no unit, only a loop', () => {
  const hallway = zone({ unit: null, control: 'duty_cycle', channels: 1 });
  assert.equal(zoneTrouble(hallway), null);
  assert.match(zoneTrouble({ ...hallway, channels: 0 })?.text ?? '', /No loop yet/);
  assert.match(zoneTrouble({ ...hallway, control: 'room_unit' })?.text ?? '', /Not controlled yet/);
});

// Review, 20.12.2026: a zone whose unit is silent runs the failsafe's duty, and its trouble names it.
test('a zone’s trouble names a silent unit with the failsafe’s level', () => {
  const silent = zone({ stale: true, regulation: 'lost', duty: 0.3, current: null });
  assert.deepEqual(zoneTrouble(silent), {
    severity: 'bad',
    text: 'Its room unit does not answer. No temperature to go by: heating blind, on 30 % of the time',
  });
  assert.equal(
    zoneTrouble({ ...silent, regulation: 'holding' })?.text,
    'Its room unit does not answer. No new temperature for 5 min: going by the last one',
  );
  assert.equal(zoneTrouble({ ...silent, regulation: 'ok' })?.text, 'Its room unit does not answer');
  assert.equal(zoneTrouble(zone({ regulation: 'boot' }))?.severity, 'wait');
  assert.equal(zoneTrouble(zone({ unit: null }))?.severity, 'wait');
  assert.equal(zoneTrouble(zone({ clamped: true }))?.severity, 'note');
  assert.equal(zoneTrouble(zone()), null);
});

test('a house where all is well wants no look', () => {
  const h = house([zone()], [device('root', { kind: 'coordinator' }), device('1')]);
  assert.deepEqual(attention(h, CLOCK), []);
  assert.equal(worst([]), null);
});

test('what wants a look comes worst first, each leading to its page, a silent unit said once', () => {
  const h = house(
    [
      zone({ zone: 0, name: 'Hall', unit: null }),
      zone({ zone: 1, name: 'Study', unit: '5-1', stale: true, regulation: 'lost' }),
      zone({ zone: 2, name: null, unit: '1', regulation: 'holding' }),
    ],
    [
      device('root', { kind: 'coordinator' }),
      device('1', { errors: ['sensor_fault'] }),
      device('2'),
      device('5', { kind: 'coordinator', stale: true }),
      device('5-1', { stale: true }),
    ],
  );
  const items = attention(h, { utc: null, at: 0 });
  assert.deepEqual(
    items.map((i) => [i.severity, i.about, i.route]),
    [
      ['bad', 'Study', { view: 'room', zone: 1 }],
      ['bad', 'Coordinator', { view: 'device', path: '5' }],
      ['wait', 'Hall', { view: 'room', zone: 0 }],
      ['wait', 'Zone 3', { view: 'room', zone: 2 }],
      ['wait', 'Zone 3', { view: 'device', path: '1' }],
      ['wait', 'Room unit on port 2', { view: 'device', path: '2' }],
      ['wait', 'Root coordinator', { view: 'device', path: 'root' }],
    ],
  );
  assert.equal(items[4]?.text, 'A sensor of its own is faulty');
  assert.equal(worst(items), 'bad');
  assert.equal(worst(items.slice(2)), 'wait');
});

test('a broker that is set and not reached wants a look, one that is off or still connecting does not', () => {
  const mqtt = (state: string, failed: string | null) => ({ ...house([], []), mqtt: { ...BROKER, state, failed } });
  assert.deepEqual(
    attention(mqtt('connecting', 'refused'), CLOCK).map((i) => [i.severity, i.about, i.route]),
    [['wait', 'MQTT', { view: 'settings' }]],
  );
  for (const state of ['off', 'waiting', 'connecting', 'online'])
    assert.deepEqual(attention(mqtt(state, null), CLOCK), []);
});

test('a clock far from this computer’s is a note', () => {
  const items = attention(house([], []), { utc: 60_000, at: 0 });
  assert.deepEqual(
    items.map((i) => [i.severity, i.text]),
    [['note', 'Its clock is 1 min ahead of this computer']],
  );
});

test('a silent unit of a zone is the zone’s trouble, one of no zone its own', () => {
  assert.equal(deviceTrouble(device('1', { stale: true }), zone()), null);
  assert.equal(deviceTrouble(device('1', { stale: true }), undefined)?.severity, 'bad');
  assert.equal(health(device('1', { stale: true, errors: ['sensor_fault'] })), 'stale');
  assert.equal(health(device('1', { errors: ['sensor_fault'] })), 'errors');
  assert.equal(health(device('1')), 'ok');
});

test('a certificate of the owner’s that ends soon wants a look', () => {
  const h = (until: number) => ({ ...house([], []), certificate: { ...OWN_CERTIFICATE, until } });
  assert.deepEqual(attention(h(CLOCK.utc + 15 * 86_400_000), CLOCK), []);
  assert.deepEqual(
    attention(h(CLOCK.utc + 3 * 86_400_000), CLOCK).map((i) => [i.severity, i.about, i.route]),
    [['wait', 'Certificate', { view: 'settings' }]],
  );
});

test('the devices’ tab tells of a silent device, a root without its time or a failed update, not of a room’s own trouble', () => {
  const root = device('root', { kind: 'coordinator' });
  const of = (h: House) => alarms(h, CLOCK);
  assert.deepEqual(of(house([zone({ unit: '1' })], [root, device('1')])), { rooms: null, devices: null });
  // The list says a room's silent unit as the room's trouble; the device is silent all the same.
  const silent = zone({ unit: '1', stale: true, regulation: 'holding' });
  assert.deepEqual(of(house([silent], [root, device('1', { stale: true })])), { rooms: 'bad', devices: 'bad' });
  const holding = zone({ unit: '1', regulation: 'holding' });
  assert.deepEqual(of(house([holding], [root, device('1')])), { rooms: 'wait', devices: null });
  const faulty = device('1', { errors: ['sensor_fault'] });
  assert.deepEqual(of(house([zone({ unit: '1' })], [root, faulty])), { rooms: 'wait', devices: 'wait' });
  const unset = { rooms: 'wait', devices: 'wait' };
  assert.deepEqual(alarms(house([], [root]), { utc: null, at: 0 }), unset, 'the root’s clock');
  const unused = [root, device('2')];
  assert.deepEqual(of(house([], unused)), { rooms: 'wait', devices: 'wait' }, 'a unit in no room wants one');
  assert.deepEqual(
    of(house([zone({ unit: null })], [root])),
    { rooms: 'wait', devices: null },
    'a room without a unit',
  );
  const refused = {
    type: 'update',
    state: 'failed',
    error: 'signature',
    version: '0.3',
    received: 0,
    size: 0,
    trial: null,
  } as const;
  assert.deepEqual(of({ ...house([], [root]), update: refused }), { rooms: 'wait', devices: 'wait' });
});

/** The coordinator on the root's port 1, its ports 1 and 2 for room units, and what the root holds on them. */
function below(zones: Zone[], devices: Device[], ports: Board['ports'] = ['room_unit', 'room_unit', null]): House {
  const takes = { room_unit: 0b11, uplink_slave: 0b100, uplink_master: 0b11, actuator_out: 0 };
  const board: Board = { type: 'board', path: '1', ports, takes, uplink: 3, minOpen: 0 };
  const coordinator = device('1', { kind: 'coordinator', errors: ['port_link'] });
  return {
    ...house(zones, [device('root', { kind: 'coordinator' }), coordinator, ...devices]),
    boards: new Map([['1', board]]),
  };
}

const abouts = (h: House): string[] => attention(h, CLOCK).map((item) => `${item.about}: ${item.text}`);

// Owner, 24.12.2026: a room's unit that does not answer was said twice, as the room's and as its coordinator's port.
const LIVING = zone({ zone: 0, name: 'Living room', unit: '1-1' });
const BEDROOM = zone({ zone: 1, name: 'Bedroom', unit: '1-2', stale: true });
const BEDROOM_SAYS = 'Bedroom: Its room unit does not answer';
const PORT_SAYS = 'Coordinator: Nothing answers on a port set up for a device';

test('a silent port is not said of its coordinator where its room says it', () => {
  assert.deepEqual(abouts(below([LIVING, BEDROOM], [device('1-1')])), [BEDROOM_SAYS]);
  // The same for a unit the root holds and no longer hears, in a room or in none.
  assert.deepEqual(abouts(below([LIVING, BEDROOM], [device('1-1'), device('1-2', { stale: true })])), [BEDROOM_SAYS]);
  assert.deepEqual(abouts(below([LIVING], [device('1-1'), device('1-2', { stale: true })])), [
    'Room unit on port 1.2: Does not answer',
  ]);
});

test('a silent port is said of its coordinator where nothing else says it', () => {
  // A port set up for a device that was never found, in no room.
  assert.deepEqual(abouts(below([LIVING], [device('1-1')])), [PORT_SAYS]);
  // One of two silent ports is a room's: the other still wants saying.
  assert.deepEqual(abouts(below([BEDROOM], [])), [BEDROOM_SAYS, PORT_SAYS]);
  // Its ports not told: nothing to go by.
  const untold = { ...below([LIVING, BEDROOM], [device('1-1')]), boards: new Map() };
  assert.deepEqual(abouts(untold), [BEDROOM_SAYS, PORT_SAYS]);
  // No port of it is silent as far as the page knows: the coordinator knows better.
  assert.deepEqual(abouts(below([LIVING], [device('1-1')], ['room_unit', null, null])), [PORT_SAYS]);
});

test('a coordinator’s other errors stay where its silent port is its room’s', () => {
  const said = below([LIVING, BEDROOM], [device('1-1')]);
  const coordinator = device('1', { kind: 'coordinator', errors: ['port_link', 'nvm_fault'] });
  const more = { ...said, devices: new Map([...said.devices, ['1', coordinator]]) };
  assert.equal(abouts(more).length, 2);
  assert.ok(!abouts(more)[1]?.includes('Nothing answers'));
});

test('the devices’ tab still marks a silent port that the list says as its room’s', () => {
  assert.equal(alarms(below([LIVING, BEDROOM], [device('1-1')]), CLOCK).devices, 'wait');
});

test('loops opened or closed by hand are a note of their room, until they go back', () => {
  const until = 600_000;
  const root = device('root', {
    kind: 'coordinator',
    channels: [{ zone: 0, nc: false, valve: 'closed', feed: 'on', turn: null, test: { until, room: true } }],
  });
  const h = house([zone({ zone: 0, name: 'Hall', unit: '1', board: 'root', channels: 1 })], [root]);
  const notes = attention(h, CLOCK).filter((item) => item.severity === 'note');
  assert.deepEqual(notes, [
    {
      severity: 'note',
      about: 'Hall',
      text: `Its loop is closed by hand until ${clock(until)}`,
      route: { view: 'room', zone: 0 },
    },
  ]);
});
