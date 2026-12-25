import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MOST_MIN, lengthWords, until, untilWords } from './hold.ts';

/** 25.12.2026 at `hour`:`minute`, by this computer's clock. */
function at(hour: number, minute: number, second = 0): number {
  return new Date(2026, 11, 25, hour, minute, second).getTime();
}

test('a hold until an hour later today is that many minutes', () => {
  assert.deepEqual(until('22:15', at(20, 0)), { kind: 'ok', minutes: 135, at: at(22, 15), tomorrow: false });
  assert.deepEqual(until('20:01', at(20, 0, 20)), { kind: 'ok', minutes: 1, at: at(20, 1), tomorrow: false });
});

test('an hour already past is tomorrow’s', () => {
  const hold = until('07:00', at(20, 0));
  assert.deepEqual(hold, { kind: 'ok', minutes: 660, at: at(7, 0) + 86_400_000, tomorrow: true });
  assert.equal(
    untilWords(hold),
    `Until ${new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' }).format(at(7, 0))} tomorrow, 11 h from now.`,
  );
});

test('the minute that runs now is tomorrow’s, and too far', () => {
  assert.deepEqual(until('20:00', at(20, 0, 10)), { kind: 'far' });
});

test('the next minute is a minute away today, however far the running one has got', () => {
  assert.deepEqual(until('20:01', at(20, 0, 40)), { kind: 'ok', minutes: 1, at: at(20, 1), tomorrow: false });
  assert.deepEqual(until('20:01', at(20, 0, 59)), { kind: 'ok', minutes: 1, at: at(20, 1), tomorrow: false });
});

test('a hold ends at its hour or within the minute after, never the minute before', () => {
  // The root takes whole minutes: 134 of them from 20:00:40 would end at 22:14:40, which reads 22:14.
  assert.deepEqual(until('22:15', at(20, 0, 40)), { kind: 'ok', minutes: 135, at: at(22, 15), tomorrow: false });
});

test('an hour beyond the longest hold is said to be too far', () => {
  assert.equal(MOST_MIN, 18 * 60 + 12);
  assert.equal(until('14:12', at(20, 0))?.kind, 'ok');
  assert.deepEqual(until('14:13', at(20, 0)), { kind: 'far' });
  assert.match(untilWords({ kind: 'far' }), /more than 18 h 12 min/);
});

test('what is no hour is none', () => {
  for (const text of ['', '7', '24:00', '12:60', 'noon']) assert.equal(until(text, at(20, 0)), null);
  assert.match(untilWords(null), /Choose/);
});

test('a length reads in hours and minutes', () => {
  assert.equal(lengthWords(45), '45 min');
  assert.equal(lengthWords(120), '2 h');
  assert.equal(lengthWords(560), '9 h 20 min');
});
