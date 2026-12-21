import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Fault } from './values.ts';
import { BLANK, DAY_CELLS, painted } from './week.ts';
import { readWeek, showWeek } from './weektext.ts';

test('a week reads and prints back alike', () => {
  const week = readWeek('It', '# home\nmon-fri 06:30-08:00 21.0  22:00-06:30 18.0\nsat,sun 08:00-24:00 21.5 # late\n');
  const cell = (day: number, h: number, m: number) => week[day * DAY_CELLS + h * 2 + m / 30];
  assert.equal(cell(1, 6, 30), 21);
  assert.equal(cell(1, 8, 0), null);
  assert.equal(cell(5, 6, 0), 18, 'Friday’s night runs into Saturday');
  assert.equal(cell(0, 0, 0), null, 'Sunday has none to run into Monday');
  const text = showWeek(week);
  assert.ok(text.startsWith('mon 06:30-08:00 21.0  22:00-24:00 18.0\ntue 00:00-06:30 18.0  06:30-08:00 21.0'), text);
  assert.ok(text.endsWith('\nsun 08:00-24:00 21.5\n'), text);
  assert.deepEqual(readWeek('It', text), week);
  assert.equal(showWeek(BLANK), '');
  assert.deepEqual(readWeek('It', ''), BLANK);
});

test('a later range wins, a night runs from Sunday into Monday, and a whole day is a day', () => {
  assert.equal(readWeek('It', 'sun 22:00-02:00 18')[0], 18);
  const day = readWeek('It', 'wed 00:00-00:00 19.5  12:00-12:30 21');
  assert.deepEqual(day, painted(painted(BLANK, 2, 0, DAY_CELLS, 19.5), 2, 24, 25, 21));
});

test('mistakes are named', () => {
  for (const bad of [
    'mon 06:15-07:00 21.0',
    'fri-mon 06:00-07:00 20',
    'mon 06:00-07:00 31.0',
    'mon 06:00-07:00 4',
    'mon 06:00 20',
    'mon 06:00-07:00',
    'mon',
    'xyz 06:00-07:00 20',
    'mon 24:30-25:00 20',
    'mon 06:00-07:00 20.55',
  ]) {
    assert.throws(() => readWeek('It', bad), Fault, bad);
  }
});
