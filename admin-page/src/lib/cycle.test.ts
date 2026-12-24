import assert from 'node:assert/strict';
import { test } from 'node:test';

import { dial, leftWords, openMinutesOf, openWords } from './cycle.ts';
import { zone } from './testing.ts';

const MIN = 60_000;
const HALLWAY = zone({ unit: null, control: 'duty_cycle', share: 30, channels: 1, open: true, switchAt: 12 * MIN });

test('the open part of a cycle is what the coordinator makes of the share', () => {
  assert.deepEqual([0, 1, 5, 30, 95, 96, 100].map(openMinutesOf), [0, 6, 6, 36, 114, 120, 120]);
  assert.equal(openWords(30), 'Open 36 min of every 2 h');
  assert.equal(openWords(50), 'Open 1 h of every 2 h');
  assert.equal(openWords(75), 'Open 1 h 30 min of every 2 h');
  assert.deepEqual([openWords(0), openWords(98)], ['Never open', 'Open all the time']);
});

test('the dial goes round through the open part, then the closed one', () => {
  assert.deepEqual(dial(HALLWAY, 0), { open: 0.3, at: 0.2 });
  assert.deepEqual(dial({ ...HALLWAY, open: false, switchAt: 42 * MIN }, 0), { open: 0.3, at: 0.65 });
  assert.deepEqual(dial(HALLWAY, 15 * MIN), { open: 0.3, at: 0.3 }, 'overdue: it waits at the switch');
  assert.deepEqual(dial({ ...HALLWAY, switchAt: 99 * MIN }, 0), { open: 0.3, at: 0 }, 'a share just changed');
  assert.deepEqual(dial({ ...HALLWAY, share: 100, switchAt: null }, 0), { open: 1, at: null });
  assert.deepEqual(dial(HALLWAY, null), { open: 0.3, at: null }, 'the root’s time not known');
});

test('how long is left, in seconds at the last', () => {
  assert.deepEqual(
    [102 * MIN, 2 * 60 * MIN, 12 * MIN, 59_000, 0].map((ms) => leftWords(ms, 0)),
    ['in 1 h 42 min', 'in 2 h', 'in 12 min', 'in 59 s', 'any moment now'],
  );
});
