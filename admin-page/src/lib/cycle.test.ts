import assert from 'node:assert/strict';
import { test } from 'node:test';

import { dial, leftWords, nextTurn, openMinutesOf, openWords } from './cycle.ts';
import { zone } from './testing.ts';

const MIN = 60_000;
const HALLWAY = zone({ unit: null, control: 'duty_cycle', share: 30, channels: 1, open: true, switchMinutes: 12 });

test('the open part of a cycle is what the coordinator makes of the share', () => {
  assert.deepEqual([0, 1, 5, 30, 95, 96, 100].map(openMinutesOf), [0, 6, 6, 36, 114, 120, 120]);
  assert.equal(openWords(30), 'Open 36 min of every 2 h');
  assert.equal(openWords(50), 'Open 1 h of every 2 h');
  assert.equal(openWords(75), 'Open 1 h 30 min of every 2 h');
  assert.deepEqual([openWords(0), openWords(98)], ['Never open', 'Open all the time']);
});

test('the next switch settles on the moment the minutes change, and starts anew after a switch', () => {
  const first = nextTurn(HALLWAY, 0, undefined, undefined);
  assert.equal(first, 12 * MIN);
  const later = { ...HALLWAY, switchMinutes: 11 };
  const settled = nextTurn(later, 20_000, HALLWAY, first);
  assert.equal(settled, 11 * MIN + 20_000);
  assert.equal(nextTurn({ ...later, switchMinutes: 10 }, 20_000 + MIN, later, settled), settled, 'stays there');
  const closed = { ...HALLWAY, open: false, switchMinutes: 84 };
  assert.equal(nextTurn(closed, 12 * MIN, later, settled), 96 * MIN);
  assert.equal(nextTurn({ ...HALLWAY, share: 50, switchMinutes: 36 }, 0, HALLWAY, first), 36 * MIN, 'another share');
  // Review, 24.12.2026: a page asleep for a whole cycle kept the hour a minute early.
  assert.equal(nextTurn(HALLWAY, 240 * MIN, HALLWAY, first), 252 * MIN, 'of a cycle long past');
  assert.equal(nextTurn({ ...HALLWAY, switchMinutes: 0 }, 0, HALLWAY, first), null);
});

test('the dial goes round through the open part, then the closed one', () => {
  assert.deepEqual(dial(HALLWAY, 12 * MIN, 0), { open: 0.3, at: 0.2 });
  assert.deepEqual(dial({ ...HALLWAY, open: false }, 42 * MIN, 0), { open: 0.3, at: 0.65 });
  assert.deepEqual(dial(HALLWAY, 0, 5 * MIN), { open: 0.3, at: 0.3 }, 'overdue: it waits at the switch');
  assert.deepEqual(dial(HALLWAY, 99 * MIN, 0), { open: 0.3, at: 0 }, 'a share just changed');
  assert.deepEqual(dial({ ...HALLWAY, share: 100 }, null, 0), { open: 1, at: null });
});

test('how long is left, in seconds at the last', () => {
  assert.deepEqual(
    [102 * MIN, 2 * 60 * MIN, 12 * MIN, 59_000, 0].map((ms) => leftWords(ms, 0)),
    ['in 1 h 42 min', 'in 2 h', 'in 12 min', 'in 59 s', 'any moment now'],
  );
});
