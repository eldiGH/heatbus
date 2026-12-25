import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import type { Channel } from './messages.ts';
import { ValveTest, type ValveTestState, testOf } from './valvetest.ts';

/** Three channels, the one `tested` opened or closed by hand. */
function channels(tested: number | null, open = false): Channel[] {
  return [0, 1, 2].map((channel) => ({
    zone: channel,
    nc: false,
    valve: channel === tested && open ? 'open' : 'closed',
    feed: 'off',
    turn: null,
    test: channel === tested ? { until: null } : null,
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

test('what the channels show of a test', () => {
  assert.equal(testOf(channels(null)), null);
  assert.deepEqual(testOf(channels(2, true)), { channel: 2, open: true });
  assert.deepEqual(testOf(channels(0)), { channel: 0, open: false });
});

test('a channel is opened by hand, waited for until the board shows it, and ended', async () => {
  const b = bench();
  b.valves.feed(channels(null));
  await b.valves.want({ channel: 1, open: true });
  assert.deepEqual(b.asked, [{ type: 'channel_test', path: '5', channel: 1, open: true }]);
  assert.deepEqual(b.state().asked, { channel: 1, open: true });
  await b.valves.want({ channel: 2, open: true });
  assert.equal(b.asked.length, 1, 'one ask at a time');
  b.valves.feed(channels(1, false));
  assert.notEqual(b.state().asked, undefined, 'the test before it');
  b.valves.feed(channels(1, true));
  assert.deepEqual([b.state(), b.timers.length], [{ asked: undefined, error: null }, 0]);
  await b.valves.want(null);
  assert.deepEqual(b.asked[1], { type: 'channel_test', path: '5', open: null });
  assert.equal(b.state().asked, null);
  b.valves.feed(channels(null));
  assert.equal(b.state().asked, undefined);
  await b.valves.want(null);
  assert.equal(b.state().asked, undefined, 'over already: the board shows it');
});

test('one refused, or never shown, says so', async () => {
  const refused = bench({ kind: 'refused', reason: 'unreachable' });
  await refused.valves.want({ channel: 1, open: true });
  assert.equal(refused.state().asked, undefined);
  assert.match(refused.state().error ?? '', /does not answer/);
  const silent = bench();
  await silent.valves.want({ channel: 1, open: true });
  silent.timers[0]?.f();
  assert.equal(silent.state().asked, undefined);
  assert.match(silent.state().error ?? '', /does not show it/);
  await silent.valves.want({ channel: 1, open: false });
  assert.equal(silent.state().error, null);
  silent.valves.drop();
  assert.equal(silent.timers.length, 1, 'only the one that ran out');
});
