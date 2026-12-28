import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Fault, HOUSE, ZONE, read, readAll, show, showAll } from './values.ts';

test('a value reads as the tool writes it, and back', () => {
  const cases = [
    ['temperature', 21.5, '21.5 °C'],
    ['temperature', 16, '16.0 °C'],
    ['difference', 5, '5.0 K'],
    ['metres', 0, '0.0 m'],
    ['percent', 30, '30 %'],
    ['duration', 0, 'forever'],
    ['duration', 5400, '1h30m'],
    ['duration', 7205, '2h5s'],
    ['switch', 0, 'off'],
    ['switch', 1, 'on'],
    ['choice', 'normally_open', 'normally_open'],
    ['offset', -210, '-03:30'],
    ['offset', 0, '+00:00'],
    ['clock', 120, '02:00'],
    ['minutes', 60, '60 min'],
    ['rule', 1050, 'M10.5.0'],
    ['+°C', -0.35, '-0.35 °C'],
    ['+%', 1.5, '1.50 %'],
    ['+ppm', -40, '-40 ppm'],
    ['+hPa', -5, '-0.05 hPa'],
  ] as const;
  for (const [shape, value, text] of cases) {
    assert.equal(show(shape, value), text);
    assert.equal(read(shape, 'it', text), value, text);
  }
});

test('the other forms the tool takes are taken, and nothing else', () => {
  assert.equal(read('temperature', 'it', '21,5C'), 21.5);
  assert.equal(read('temperature', 'it', ' 21 '), 21);
  assert.equal(read('duration', 'it', '90m'), 5400);
  assert.equal(read('duration', 'it', '45'), 45);
  assert.equal(read('switch', 'it', 'yes'), 1);
  assert.equal(read('choice', 'it', 'normally-open'), 'normally_open');
  assert.equal(read('offset', 'it', '05:45'), 345);
  assert.equal(read('rule', 'it', '3.5.0'), 350);
  assert.equal(read('+°C', 'it', '+0,3'), 0.3);
  assert.equal(read('+hPa', 'it', '−1.5hPa'), -150);
  assert.ok(Object.is(read('+hPa', 'it', '-0'), 0));
  const wrong = [
    ['+°C', '0.355'],
    ['+°C', '-'],
    ['+ppm', '1.5'],
    ['+%', '1.5 °C'],
    ['temperature', 'warm'],
    ['temperature', '21.55'],
    ['temperature', ''],
    ['duration', '0h'],
    ['duration', '20h'],
    ['duration', '1h x'],
    ['switch', 'maybe'],
    ['choice', 'a"b'],
    ['offset', '1'],
    ['clock', '24:00'],
    ['minutes', 'an hour'],
    ['rule', 'M13.1.0'],
    ['rule', 'M3.6.0'],
  ] as const;
  for (const [shape, text] of wrong) assert.throws(() => read(shape, 'it', text), Fault, text);
});

test('settings are written by name in order, and read under the register’s name too', () => {
  assert.deepEqual(showAll(ZONE, { normal: 21, min: 16, guard: 0 }), [
    ['guard', 'off'],
    ['min', '16.0 °C'],
    ['setpoint', '21.0 °C'],
  ]);
  const texts = new Map([
    ['clock_show', 'time'],
    ['accent', 'default'],
  ]);
  assert.deepEqual(readAll(HOUSE, 'It', texts), { clock_show: 'time' });
  assert.throws(() => readAll(ZONE, 'It', new Map([['colour', 'red']])), /no setting “colour”/);
  const twice = new Map([
    ['min', '16'],
    ['setpoint_min', '17'],
  ]);
  assert.throws(() => readAll(ZONE, 'It', twice), /min is given twice/);
});
