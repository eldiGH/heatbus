import assert from 'node:assert/strict';
import { test } from 'node:test';

import { device } from './testing.ts';
import { EMPTY, type House } from './tree.ts';
import { countWords, sensorsWords, unitWords, volts, whereOf } from './unit.ts';

const WELL = { supply: 23.9, chip: 26, sensorsOk: true };

test('what a room unit tells of itself, in words', () => {
  assert.equal(volts(23.94), '23.9 V');
  assert.equal(volts(null), '–');
  assert.equal(sensorsWords(WELL), 'All well');
  assert.equal(sensorsWords({ ...WELL, sensorsOk: false }), 'Not all well');
  assert.equal(sensorsWords({ ...WELL, sensorsOk: null }), '–');
  assert.equal(sensorsWords(null), '–');
  assert.equal(countWords(0), null);
  assert.equal(countWords(null), null);
  assert.equal(countWords(3), '3 since its start');
});

test('a device hangs on a port of the coordinator above it', () => {
  const devices = [device('root', { kind: 'coordinator' }), device('5', { kind: 'coordinator' }), device('5-2')];
  const house: House = { ...EMPTY, devices: new Map(devices.map((d) => [d.path, d])) };
  assert.deepEqual(whereOf(house, '5-2'), { words: 'Port 2 of coordinator', to: { view: 'device', path: '5' } });
  assert.deepEqual(whereOf(house, '5'), {
    words: 'Port 5 of root coordinator',
    to: { view: 'device', path: 'root' },
  });
  assert.equal(whereOf(house, 'root'), null);
  assert.equal(whereOf(house, '4-1'), null, 'the root holds no coordinator there');
});

test('how the unit is, in a word', () => {
  const unit = device('1', { unit: WELL });
  assert.equal(unitWords(unit, null), 'Answers');
  assert.equal(unitWords({ ...unit, errors: ['sensor_fault'] }, null), 'Reports errors');
  assert.equal(unitWords({ ...unit, stale: true }, 'Silent since 12:03'), 'Silent since 12:03');
  assert.equal(unitWords({ ...unit, stale: true }, null), 'Does not answer');
});
