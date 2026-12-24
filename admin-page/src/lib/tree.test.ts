import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Message } from './messages.ts';
import { device, zone } from './testing.ts';
import { EMPTY, HISTORY_MS, type House, apply, hops, ordered, zoneOf } from './tree.ts';

/** `house` after each message, at `at`. */
function run(house: House, at: number, ...messages: Message[]): House {
  return messages.reduce((h, m) => apply(h, m, at), house);
}

const hello: Message = { type: 'hello', firmware: [0, 1], protocol: [1, 1], login: 0, page: null };
const clock: Message = { type: 'clock', utc: 0, down: false };

test('zones and devices are kept by number and path, and gone removes them', () => {
  let h = run(EMPTY, 0, zone(), device('1'), device('root', { kind: 'coordinator' }));
  assert.equal(h.zones.get(0)?.name, 'Living room');
  assert.deepEqual([...h.devices.keys()], ['1', 'root']);
  h = run(h, 1, { type: 'gone', what: { zone: 0 } }, { type: 'gone', what: { path: '1' } });
  assert.equal(h.zones.size, 0);
  assert.equal(h.history.size, 0);
  assert.deepEqual([...h.devices.keys()], ['root']);
});

test('each reading is marked when it last changed, a zone’s and a device’s', () => {
  const readings = { temperature: 20, humidity: 45, co2: 600, voc: 100, nox: 1, pressure: null, lux: 10 };
  let h = run(EMPTY, 0, zone({ current: 20, humidity: 45 }), device('1', { readings }));
  h = run(h, 3000, zone({ current: 20.1, humidity: 45 }), device('1', { readings: { ...readings, co2: 610 } }));
  assert.deepEqual(h.marks.get(0), { current: { at: 3000, seen: true }, humidity: { at: 0, seen: false } });
  assert.deepEqual(h.marks.get('1')?.co2, { at: 3000, seen: true });
  assert.deepEqual(h.marks.get('1')?.lux, { at: 0, seen: false });
  assert.equal(h.marks.get('1')?.pressure, undefined, 'no reading, no mark');
  h = run(h, 4000, { type: 'gone', what: { zone: 0 } }, { type: 'gone', what: { path: '1' } });
  assert.equal(h.marks.size, 0);
});

test('a feed lost and back starts every mark anew: the page did not see the gap', () => {
  let h = run(EMPTY, 0, hello, clock, zone({ current: 20 }), clock);
  h = run(h, 5000, zone({ current: 20.1 }));
  assert.deepEqual(h.marks.get(0)?.current, { at: 5000, seen: true });
  // Twelve minutes with no feed, then the same value and another.
  const back = 5000 + 12 * 60_000;
  h = run(h, back, hello, clock, zone({ current: 20.1, humidity: 50 }), clock);
  assert.deepEqual(h.marks.get(0), { current: { at: back, seen: false }, humidity: { at: back, seen: false } });
  h = run(h, back + 1000, zone({ current: 20.2, humidity: 50 }));
  assert.deepEqual(h.marks.get(0)?.current, { at: back + 1000, seen: true });
});

test('a zone’s temperatures are kept as they change, for half an hour', () => {
  let h = run(EMPTY, 0, zone({ current: 20 }));
  h = run(h, 1000, zone({ current: 20, duty: 50 }));
  h = run(h, 2000, zone({ current: 20.1 }));
  assert.deepEqual(h.history.get(0), [
    { at: 0, value: 20 },
    { at: 2000, value: 20.1 },
  ]);
  h = run(h, 2000 + HISTORY_MS + 1, zone({ current: 20.2 }));
  assert.deepEqual(
    h.history.get(0)?.map((s) => s.value),
    [20.1, 20.2],
    'the newest before the window kept',
  );
  const before = h.history;
  h = run(h, 3000 + HISTORY_MS, zone({ current: null }));
  assert.equal(h.history, before, 'no temperature, nothing recorded');
});

test('a feed opened again drops what its first pass did not send, after its second clock', () => {
  let h = run(EMPTY, 0, zone(), zone({ zone: 1, unit: '2' }), device('1'), device('2'));
  h = run(h, 1, hello, clock, zone(), device('1'));
  assert.equal(h.zones.size, 2, 'kept while the pass runs');
  h = run(h, 2, clock);
  assert.deepEqual([...h.zones.keys()], [0]);
  assert.deepEqual([...h.devices.keys()], ['1']);
  assert.equal(h.confirming, null);
  h = run(h, 3, clock, zone({ zone: 4 }));
  assert.equal(h.zones.size, 2, 'and after it, nothing is dropped');
});

test('devices in the tree’s order, with their depth', () => {
  const devices = new Map(['2-1', '10', '2', 'root', '1', '2-10', 'x'].map((p) => [p, device(p)]));
  assert.deepEqual(
    ordered(devices).map((p) => [p.device.path, p.depth]),
    [
      ['root', 0],
      ['1', 1],
      ['2', 1],
      ['2-1', 2],
      ['2-10', 2],
      ['10', 1],
    ],
  );
  assert.deepEqual(hops('3-1'), [3, 1]);
  assert.equal(hops('0'), null);
  assert.equal(zoneOf(new Map([[0, zone()]]), '1')?.name, 'Living room');
});

// Review, 20.12.2026: the newest sample before the window still holds at its start.
test('a temperature steady for longer than the window keeps its level', () => {
  let h = run(EMPTY, 0, zone({ current: 20 }));
  h = run(h, HISTORY_MS + 60_000, zone({ current: 20.5 }));
  assert.deepEqual(h.history.get(0), [
    { at: 0, value: 20 },
    { at: HISTORY_MS + 60_000, value: 20.5 },
  ]);
  h = run(h, 3 * HISTORY_MS, zone({ current: 21 }));
  assert.deepEqual(
    h.history.get(0)?.map((s) => s.value),
    [20.5, 21],
    'only the newest of those before the window',
  );
});

test('a duty cycle’s next switch is kept on the page’s clock', () => {
  const hallway = zone({ unit: null, control: 'duty_cycle', open: true, switchMinutes: 12 });
  let h = run(EMPTY, 1000, hallway);
  assert.equal(h.turns.get(0), 1000 + 12 * 60_000);
  h = run(h, 31_000, { ...hallway, switchMinutes: 11 });
  assert.equal(h.turns.get(0), 31_000 + 11 * 60_000);
  assert.equal(run(h, 40_000, { type: 'gone', what: { zone: 0 } }).turns.size, 0);
});
