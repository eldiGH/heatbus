import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { device } from './testing.ts';
import { EMPTY, type House } from './tree.ts';
import {
  calibrates,
  countWords,
  OFFSETS,
  offsetOf,
  offsetShown,
  offsetWords,
  sensorRows,
  sensorsWords,
  unitSettings,
  unitWords,
  volts,
  whereOf,
} from './unit.ts';

const WELL = { supply: 23.9, chip: 26, sensorsOk: true, fitted: null, healthy: null, offsets: null };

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

test('each sensor works, has failed, or is not fitted', () => {
  assert.equal(sensorRows(WELL, []), null, 'a root that does not tell which it has');
  assert.equal(sensorRows(null, []), null);
  const rows = sensorRows({ ...WELL, fitted: 0b01011, healthy: 0b01001 }, []);
  assert.deepEqual(
    rows?.map(({ name, state, words }) => [name, state, words]),
    [
      ['Temperature and humidity', 'well', 'Works'],
      ['CO₂', 'failed', 'Does not answer'],
      ['VOC and NOx', 'absent', 'Not fitted'],
      ['Pressure', 'well', 'Works'],
      ['Light', 'absent', 'Not fitted'],
    ],
  );
  assert.deepEqual(
    rows.map(({ offsets }) => offsets),
    [['cal_temp', 'cal_rh'], ['cal_co2'], [], ['cal_pressure'], []],
  );
  assert.ok(calibrates(rows));
  assert.ok(!calibrates(sensorRows({ ...WELL, fitted: 0b10100, healthy: 0b10100 }, []) ?? []), 'none with an offset');
  assert.ok(!calibrates(sensorRows({ ...WELL, fitted: 0, healthy: 0 }, []) ?? []), 'a unit with no sensors');
});

test('a thermometer that answers and is not believed is said to read wrong', () => {
  const words = (healthy: number) =>
    sensorRows({ ...WELL, fitted: 0b01011, healthy }, ['sensor_wrong'])?.map((row) => row.words);
  assert.deepEqual(words(0b01011), ['Reads wrong: not used', 'Works', 'Not fitted', 'Works', 'Not fitted']);
  assert.equal(words(0b01010)?.[0], 'Does not answer', 'once it fails too, that is what to look at');
});

test('an offset is shown and typed in its own unit', () => {
  assert.equal(offsetShown('cal_temp', -0.35), '-0.35');
  assert.equal(offsetShown('cal_pressure', 150), '1.5');
  assert.equal(offsetShown('cal_co2', 0), '0');
  assert.equal(offsetWords('cal_temp', -0.35), '−0.35 °C');
  assert.equal(offsetWords('cal_pressure', 150), '+1.5 hPa');
  assert.equal(offsetWords('cal_rh', 0), 'None');
  assert.equal(offsetOf('cal_temp', ' -0,35 '), -0.35);
  assert.equal(offsetOf('cal_temp', '−0.354'), -0.35, 'to what the unit keeps');
  assert.equal(offsetOf('cal_pressure', '1.5'), 150, 'typed in hPa, kept in Pa');
  assert.equal(offsetOf('cal_co2', '12.4'), 12);
  assert.equal(offsetOf('cal_rh', ''), 0, 'nothing typed is none');
  assert.ok(Object.is(offsetOf('cal_temp', '-0.001'), 0), 'never -0');
  assert.equal(offsetOf('cal_temp', 'warm'), null);
  assert.equal(offsetOf('cal_temp', '5.1'), null, 'further than the unit takes');
  assert.equal(offsetOf('cal_temp', '-5'), -5);
  assert.equal(offsetOf('cal_pressure', '-51'), null);
});

test('each offset is offered as far as its register takes', () => {
  const spec = readFileSync(new URL('../../../spec/registers.toml', import.meta.url), 'utf8');
  for (const key of ['cal_temp', 'cal_rh', 'cal_co2', 'cal_pressure'] as const) {
    const register = spec.split(`name = "${key}_offset"`)[1]?.split('[[block.register]]')[0] ?? '';
    const [, low, high] = /range = \[(-?\d+), (\d+)\]/.exec(register) ?? [];
    const decimals = Number(/decimals = (\d)/.exec(register)?.[1] ?? 0);
    const { limit, scale } = OFFSETS[key];
    const kept = limit * scale * 10 ** decimals;
    assert.deepEqual([low, high], [String(-kept), String(kept)], key);
  }
});

test('only the offsets changed are sent, to the unit by its path', () => {
  assert.equal(
    JSON.stringify(unitSettings('1-2', { cal_temp: -0.35, cal_pressure: 150 })),
    '{"type":"board_settings","path":"1-2","cal_temp":-0.35,"cal_pressure":150}',
  );
});
