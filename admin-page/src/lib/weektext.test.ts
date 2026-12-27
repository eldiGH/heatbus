import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Fault } from './values.ts';
import { BLANK, DAY_CELLS, painted, withLevel } from './week.ts';
import { readWeek, showWeek } from './weektext.ts';

test('a week reads and prints back alike', () => {
  const text =
    '# home\nlevel 1 21.0\nlevel 2 18\nlevel 5 21.5\nmon-fri 06:30-08:00 1  22:00-06:30 2\nsat,sun 08:00-24:00 5 # late\n';
  const week = readWeek('It', text);
  assert.deepEqual(week.levels, [21, 18, null, null, 21.5, null, null]);
  const cell = (day: number, h: number, m: number) => week.cells[day * DAY_CELLS + h * 2 + m / 30];
  assert.equal(cell(1, 6, 30), 1);
  assert.equal(cell(1, 8, 0), 0);
  assert.equal(cell(5, 6, 0), 2, 'Friday’s night runs into Saturday');
  assert.equal(cell(0, 0, 0), 0, 'Sunday has none to run into Monday');
  const shown = showWeek(week);
  assert.ok(shown.startsWith('level 1 21.0\nlevel 2 18.0\nlevel 5 21.5\nmon 06:30-08:00 1  22:00-24:00 2\n'), shown);
  assert.ok(shown.includes('\ntue 00:00-06:30 2  06:30-08:00 1  22:00-24:00 2\n'), shown);
  assert.ok(shown.endsWith('\nsun 08:00-24:00 5\n'), shown);
  assert.deepEqual(readWeek('It', shown), week);
  assert.equal(showWeek(BLANK), '');
  assert.deepEqual(readWeek('It', ''), BLANK);
  assert.deepEqual(readWeek('It', 'level 3 19.0'), withLevel(BLANK, 3, 19));
});

test('a week of temperatures, as before levels, takes a level for each', () => {
  const old = 'mon-fri 06:30-08:00 21.0  22:00-06:30 18.0\nsat,sun 08:00-24:00 21.0\n';
  const now = 'level 1 21.0\nlevel 2 18.0\nmon-fri 06:30-08:00 1  22:00-06:30 2\nsat,sun 08:00-24:00 1\n';
  assert.deepEqual(readWeek('It', old), readWeek('It', now));
  const whole = readWeek('It', 'level 4 19.5\nall 00:00-00:00 19.5');
  assert.deepEqual([whole.levels[3], whole.levels[0]], [19.5, null], 'the level that has it');
  assert.ok(whole.cells.every((level) => level === 4));
  const eight = Array.from({ length: 8 }, (_, n) => `mon 0${n}:00-0${n}:30 1${n}.0`).join('\n');
  assert.throws(() => readWeek('It', eight), Fault, 'more temperatures than levels');
});

test('a later range wins, a night runs from Sunday into Monday, and a whole day is a day', () => {
  assert.equal(readWeek('It', 'level 1 18\nsun 22:00-02:00 1').cells[0], 1);
  const day = readWeek('It', 'level 1 19.5\nlevel 2 21\nwed 00:00-00:00 1  12:00-12:30 2  13:00-14:00 0');
  const levels = withLevel(withLevel(BLANK, 1, 19.5), 2, 21);
  assert.deepEqual(day, painted(painted(painted(levels, 2, 0, DAY_CELLS, 1), 2, 24, 25, 2), 2, 26, 28, 0));
});

test('mistakes are named', () => {
  for (const bad of [
    'mon 06:15-07:00 1',
    'fri-mon 06:00-07:00 1',
    'mon 06:00-07:00 31.0',
    'mon 06:00-07:00 4.0',
    'mon 06:00-07:00 8',
    'mon 06:00-07:00 3',
    'mon 06:00 1',
    'mon 06:00-07:00',
    'mon',
    'xyz 06:00-07:00 1',
    'mon 24:30-25:00 1',
    'mon 06:00-07:00 20.55',
    'level 0 20.0',
    'level 8 20.0',
    'level 1 4.9',
    'level 1',
    // Review, 27.12.2026: a level's line after a range that took that level for its temperature changed the range.
    'mon 06:00-07:00 21.0\nlevel 1 18.0',
    'level 2 21.0\nlevel 2 18.0',
  ]) {
    assert.throws(() => readWeek('It', bad), Fault, bad);
  }
});
