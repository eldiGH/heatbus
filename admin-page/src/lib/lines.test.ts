import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Before, TAKEN_MS, lines } from './lines.ts';
import { clock } from './time.ts';

const UNTIL = new Date(2026, 11, 25, 16, 0).getTime();
const NOW = new Date(2026, 11, 25, 9, 0).getTime();

test('where the week is of Normal alone the large value is the normal temperature, and nothing stands under it', () => {
  assert.deepEqual(lines({ flat: true, hold: null }, NOW), {
    main: 'normal',
    label: 'Heat to',
    note: null,
    under: [],
  });
});

test('a hold over such a week says its end, and the normal temperature under it is what follows', () => {
  assert.deepEqual(lines({ flat: true, hold: { until: UNTIL, then: 21 } }, NOW), {
    main: 'hold',
    label: 'Hold at',
    note: `until ${clock(UNTIL)}`,
    under: [{ kind: 'normal', label: 'Then back to' }],
  });
});

test('a hold that is Away’s is called so', () => {
  assert.equal(lines({ flat: true, hold: { until: UNTIL, then: 21 } }, NOW, true).label, 'Away at');
  assert.equal(lines({ flat: true, hold: null }, NOW, true).label, 'Heat to', 'over in this room');
});

test('a hold of days says the day it ends', () => {
  const end = UNTIL + 3 * 86_400_000;
  const day = new Intl.DateTimeFormat(undefined, { weekday: 'short', day: 'numeric', month: 'short' }).format(end);
  assert.equal(lines({ flat: true, hold: { until: end, then: 21 } }, NOW).note, `until ${clock(end)} on ${day}`);
  const tomorrow = UNTIL + 86_400_000;
  assert.equal(
    lines({ flat: true, hold: { until: tomorrow, then: 21 } }, NOW).note,
    `until ${clock(tomorrow)} tomorrow`,
  );
});

test('where the week has other levels the normal temperature is its blank', () => {
  assert.deepEqual(lines({ flat: false, hold: null }, NOW).under, [{ kind: 'normal', label: 'Normal' }]);
  assert.equal(lines({ flat: false, hold: null }, NOW).main, 'now');
});

test('a hold over such a week is followed by the week, said over its blank', () => {
  assert.deepEqual(lines({ flat: false, hold: { until: UNTIL, then: 19.5 } }, NOW).under, [
    { kind: 'then', label: 'Then, by its week', value: 19.5 },
    { kind: 'normal', label: 'Normal' },
  ]);
});

test('a hold just after a change for good puts the normal temperature back', () => {
  const before = new Before();
  before.changed(21, 1000);
  before.changed(21.5, 1400);
  assert.equal(before.back(23, 30_000), 21);
  before.forget();
  assert.equal(before.back(23, 30_001), null, 'once only');
});

test('a hold the root did not take leaves the memory for the next try', () => {
  const before = new Before();
  before.changed(21, 0);
  assert.equal(before.back(23, 5000), 21);
  assert.equal(before.back(23, 9000), 21);
});

test('nothing is put back long after the change, at the same temperature, or once forgotten', () => {
  const before = new Before();
  before.changed(21, 0);
  assert.equal(before.back(23, TAKEN_MS + 1), null);
  before.changed(21, 0);
  assert.equal(before.back(21, 10), null);
  before.changed(21, 0);
  before.forget();
  assert.equal(before.back(23, 10), null);
});

test('a change long after the last begins from the temperature of then', () => {
  const before = new Before();
  before.changed(21, 0);
  before.changed(23, TAKEN_MS + 1);
  assert.equal(before.back(24, TAKEN_MS + 2), 23);
});
