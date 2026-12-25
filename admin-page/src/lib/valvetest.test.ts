import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import type { Channel } from './messages.ts';
import { ValveTest, type ValveTestState, minutesOf, sameTarget, testOf } from './valvetest.ts';

/** Three channels, each its own room's, the one `tested` opened or closed by hand. */
function channels(tested: number | null, open = false, until: number | null = null, room = false): Channel[] {
  return [0, 1, 2].map((channel) => ({
    zone: channel + 5,
    nc: false,
    valve: channel === tested && open ? 'open' : 'closed',
    feed: 'off',
    turn: null,
    test: channel === tested ? { until, room } : null,
  }));
}

function bench(outcome: Outcome = { kind: 'done' }) {
  const asked: Command[] = [];
  const timers: { f: () => void }[] = [];
  let state: ValveTestState = { asked: undefined, error: null };
  const valves = new ValveTest('5', {
    ask: (command) => {
      asked.push(command);
      return Promise.resolve(outcome);
    },
    after: (_, f) => {
      const timer = { f };
      timers.push(timer);
      return () => void timers.splice(timers.indexOf(timer), 1);
    },
  });
  valves.subscribe((now) => (state = now));
  return { valves, asked, timers, state: () => state };
}

/** Channel `channel` opened, or closed, for `minutes`. */
const one = (channel: number, open = true, minutes = 10) => ({ target: { channel }, open, minutes });

test('what the channels show of a test', () => {
  assert.equal(testOf(channels(null)), null);
  assert.deepEqual(testOf(channels(2, true)), { target: { channel: 2 }, open: true, until: null });
  assert.deepEqual(testOf(channels(0, false, 7, true)), { target: { zone: 5 }, open: false, until: 7 });
  assert.ok(!sameTarget({ zone: 1 }, { channel: 1 }) && sameTarget({ zone: 1 }, { zone: 1 }));
});

test('a length is whole minutes up to 8 h', () => {
  assert.deepEqual(['1', ' 45 ', '480'].map(minutesOf), [1, 45, 480]);
  for (const bad of ['', '0', '481', '-5', '1.5', '1e2', '2 h']) assert.equal(minutesOf(bad), null, bad);
});

test('a channel is opened by hand, waited for until the board shows it, and ended', async () => {
  const b = bench();
  b.valves.feed(channels(null));
  await b.valves.want(one(1));
  assert.deepEqual(b.asked, [{ type: 'valve_test', path: '5', channel: 1, open: true, minutes: 10 }]);
  assert.deepEqual(b.state().asked, one(1));
  await b.valves.want(one(2));
  assert.equal(b.asked.length, 1, 'one ask at a time');
  b.valves.feed(channels(1, false));
  assert.notEqual(b.state().asked, undefined, 'the test before it');
  b.valves.feed(channels(1, true));
  assert.deepEqual([b.state(), b.timers.length], [{ asked: undefined, error: null }, 0]);
  await b.valves.want(null);
  assert.deepEqual(b.asked[1], { type: 'valve_test', path: '5', open: null });
  assert.equal(b.state().asked, null);
  b.valves.feed(channels(null));
  assert.equal(b.state().asked, undefined);
  await b.valves.want(null);
  assert.equal(b.state().asked, undefined, 'over already: the board shows it');
});

test('a room is tested by its zone, and the same again waits for its new end', async () => {
  const b = bench();
  b.valves.feed(channels(null));
  const room = { target: { zone: 6 }, open: true, minutes: 60 };
  await b.valves.want(room);
  assert.deepEqual(b.asked, [{ type: 'valve_test', zone: 6, open: true, minutes: 60 }]);
  b.valves.feed(channels(1, true, 100));
  assert.notEqual(b.state().asked, undefined, 'the channel alone');
  b.valves.feed(channels(1, true, 100, true));
  assert.equal(b.state().asked, undefined);
  await b.valves.want(room);
  assert.notEqual(b.state().asked, undefined, 'still the one before');
  b.valves.feed(channels(1, true, 160, true));
  assert.equal(b.state().asked, undefined);
});

test('one refused, or never shown, says so', async () => {
  const refused = bench({ kind: 'refused', reason: 'unreachable' });
  await refused.valves.want(one(1));
  assert.equal(refused.state().asked, undefined);
  assert.match(refused.state().error ?? '', /does not answer/);
  const silent = bench();
  await silent.valves.want(one(1));
  silent.timers[0]?.f();
  assert.equal(silent.state().asked, undefined);
  assert.match(silent.state().error ?? '', /does not show it/);
  await silent.valves.want(one(1, false));
  assert.equal(silent.state().error, null);
  silent.valves.drop();
  assert.equal(silent.timers.length, 1, 'only the one that ran out');
});
