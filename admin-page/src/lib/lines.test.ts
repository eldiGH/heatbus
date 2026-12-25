import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Before, TAKEN_MS, lines } from './lines.ts';
import { clock } from './time.ts';

const UNTIL = new Date(2026, 11, 25, 16, 0).getTime();

test('in Manual the large value is the normal temperature, and nothing stands under it', () => {
  assert.deepEqual(lines({ mode: 'manual', hold: null }), { main: 'normal', label: 'Heat to', note: null, under: [] });
});

test('a hold in Manual says its end, and the normal temperature under it is what follows', () => {
  assert.deepEqual(lines({ mode: 'manual', hold: { until: UNTIL, then: 21 } }), {
    main: 'hold',
    label: 'Hold at',
    note: `until ${clock(UNTIL)}`,
    under: [{ kind: 'normal', label: 'Then back to' }],
  });
});

test('in Auto the normal temperature is the week’s blank', () => {
  assert.deepEqual(lines({ mode: 'auto', hold: null }).under, [{ kind: 'normal', label: 'Where its week is blank' }]);
  assert.equal(lines({ mode: 'auto', hold: null }).main, 'now');
});

test('a hold in Auto is followed by the week, said over its blank', () => {
  assert.deepEqual(lines({ mode: 'auto', hold: { until: UNTIL, then: 19.5 } }).under, [
    { kind: 'then', label: 'Then, by its week', value: 19.5 },
    { kind: 'normal', label: 'Where its week is blank' },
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
