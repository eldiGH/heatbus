import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ageWords, marked, measuredWords, silentWords, unseen } from './fresh.ts';

test('a reading is marked when it changes, and the first the page got is not seen to', () => {
  let marks = marked(undefined, undefined, { co2: 600, lux: null }, 1000);
  assert.deepEqual(marks, { co2: { at: 1000, seen: false } }, 'no mark without a value');
  marks = marked(marks, { co2: 600, lux: null }, { co2: 600, lux: null }, 2000);
  assert.deepEqual(marks, { co2: { at: 1000, seen: false } }, 'the same again is no change');
  marks = marked(marks, { co2: 600, lux: null }, { co2: 612, lux: 40 }, 3000);
  assert.deepEqual(marks, { co2: { at: 3000, seen: true }, lux: { at: 3000, seen: true } });
  marks = marked(marks, { co2: 612, lux: 40 }, { co2: null, lux: 40 }, 4000);
  assert.deepEqual(marks, { lux: { at: 3000, seen: true } }, 'a reading that went has none');
});

test('marks started anew keep their readings, none seen to change', () => {
  assert.deepEqual(unseen({ co2: { at: 1000, seen: true }, lux: { at: 0, seen: false } }, 9000), {
    co2: { at: 9000, seen: false },
    lux: { at: 9000, seen: false },
  });
});

test('a reading’s age is said from when it changed, or for how long it has not', () => {
  assert.equal(ageWords(undefined, 5000), null);
  assert.equal(ageWords({ at: 4000, seen: true }, 5000), 'changed just now');
  assert.equal(ageWords({ at: 1000, seen: true }, 43_000), 'changed 42 s ago');
  assert.equal(ageWords({ at: 0, seen: true }, 180_000), 'changed 3 min ago');
  assert.equal(ageWords({ at: 0, seen: false }, 5000), null, 'just got: nothing to say yet');
  assert.equal(ageWords({ at: 0, seen: false }, 240_000), 'no change for 4 min');
});

test('a silent device says for how long, on the root’s clock', () => {
  assert.equal(silentWords(1_000_000, 1_000_000 + 12 * 60_000), 'Silent for 12 min');
  assert.equal(silentWords(null, 1_000_000), 'Does not answer');
  assert.equal(silentWords(1_000_000, null), 'Does not answer');
  assert.equal(silentWords(1_000_000, 999_000), 'Silent for 0 s', 'a clock a moment behind');
});

test('a unit below another coordinator is read every sweep', () => {
  assert.equal(measuredWords('2'), 'Measured every second, CO₂ every 30 s.');
  assert.equal(measuredWords('5-2'), 'Measured every second, CO₂ every 30 s. Read through its coordinator every 10 s.');
});
