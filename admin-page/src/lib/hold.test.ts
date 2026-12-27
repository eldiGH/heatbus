import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MOST_MIN, fieldsOf, lengthWords, reheatWords, reheats, until, untilWords } from './hold.ts';
import { clock } from './time.ts';

/** 25.12.2026 at `hour`:`minute`, by this computer's clock. */
function at(hour: number, minute: number, second = 0): number {
  return new Date(2026, 11, 25, hour, minute, second).getTime();
}

test('a hold until an hour later today is that many minutes', () => {
  assert.deepEqual(until('22:15', '', at(20, 0)), { kind: 'ok', minutes: 135, at: at(22, 15) });
  assert.deepEqual(until('20:01', '', at(20, 0, 20)), { kind: 'ok', minutes: 1, at: at(20, 1) });
});

test('an hour already past is tomorrow’s', () => {
  const hold = until('07:00', '', at(20, 0));
  assert.deepEqual(hold, { kind: 'ok', minutes: 660, at: at(7, 0) + 86_400_000 });
  assert.equal(untilWords(hold, at(20, 0)), `Until ${clock(at(7, 0))} tomorrow, 11 h from now.`);
});

test('the minute that runs now is tomorrow’s, a day away', () => {
  assert.deepEqual(until('20:00', '', at(20, 0, 10)), { kind: 'ok', minutes: 1440, at: at(20, 0) + 86_400_000 });
});

test('the next minute is a minute away today, however far the running one has got', () => {
  assert.deepEqual(until('20:01', '', at(20, 0, 40)), { kind: 'ok', minutes: 1, at: at(20, 1) });
  assert.deepEqual(until('20:01', '', at(20, 0, 59)), { kind: 'ok', minutes: 1, at: at(20, 1) });
});

test('a hold ends at its hour or within the minute after, never the minute before', () => {
  // The root takes whole minutes: 134 of them from 20:00:40 would end at 22:14:40, which reads 22:14.
  assert.deepEqual(until('22:15', '', at(20, 0, 40)), { kind: 'ok', minutes: 135, at: at(22, 15) });
});

test('a hold until an hour of a day lasts days', () => {
  const end = new Date(2026, 11, 28, 16, 30).getTime();
  const hold = until('16:30', '2026-12-28', at(20, 0));
  assert.deepEqual(hold, { kind: 'ok', minutes: 3 * 1440 - 210, at: end });
  const day = new Intl.DateTimeFormat(undefined, { weekday: 'short', day: 'numeric', month: 'short' }).format(end);
  assert.equal(untilWords(hold, at(20, 0)), `Until ${clock(end)} on ${day}, 2 days 20 h 30 min from now.`);
  // Today, named: as with no day, but an hour that has passed is not tomorrow's.
  assert.deepEqual(until('22:15', '2026-12-25', at(20, 0)), { kind: 'ok', minutes: 135, at: at(22, 15) });
  assert.deepEqual(until('07:00', '2026-12-25', at(20, 0)), { kind: 'past' });
  assert.deepEqual(until('07:00', '2026-12-24', at(20, 0)), { kind: 'past' });
  assert.match(untilWords({ kind: 'past' }, at(20, 0)), /has passed/);
});

test('a day further off than the root counts is said to be too far', () => {
  assert.equal(MOST_MIN, Math.floor(0xffff_ffff / 60));
  assert.equal(until('12:00', '2162-01-01', at(20, 0))?.kind, 'ok');
  assert.deepEqual(until('12:00', '2163-06-01', at(20, 0)), { kind: 'far' });
  assert.match(untilWords({ kind: 'far' }, at(20, 0)), /further off/);
});

test('what is no hour or no day is none', () => {
  for (const text of ['', '7', '24:00', '12:60', 'noon']) assert.equal(until(text, '', at(20, 0)), null);
  for (const day of ['tomorrow', '2026-13-01', '2027-02-30', '28.12.2026']) {
    assert.equal(until('12:00', day, at(20, 0)), null, day);
  }
  assert.match(untilWords(null, at(20, 0)), /Choose/);
});

test('a length reads in days, hours and minutes', () => {
  assert.equal(lengthWords(45), '45 min');
  assert.equal(lengthWords(120), '2 h');
  assert.equal(lengthWords(560), '9 h 20 min');
  assert.equal(lengthWords(1440), '24 h');
  assert.equal(lengthWords(2 * 1440 - 1), '47 h 59 min');
  assert.equal(lengthWords(3 * 1440), '3 days');
  assert.equal(lengthWords(2 * 1440 + 17 * 60 + 5), '2 days 17 h 5 min');
});

test('an end is put back in its fields', () => {
  const end = new Date(2027, 0, 3, 7, 5).getTime();
  const fields = fieldsOf(end);
  assert.deepEqual(fields, { hour: '07:05', day: '2027-01-03' });
  const read = until(fields.hour, fields.day, end - 3_600_000);
  assert.deepEqual(read, { kind: 'ok', minutes: 60, at: end });
});

test('a cold change of more than a day is told that the floor warms slowly, no other', () => {
  const long = until('20:01', '2026-12-26', at(20, 0));
  assert.match(reheatWords(long, 16, 21) ?? '', /warm the room back to 21\.0°/);
  assert.equal(reheatWords(until('20:00', '2026-12-26', at(20, 0)), 16, 21), null, 'a day is not longer than a day');
  assert.equal(reheatWords(long, 21, 21), null, 'as warm as what follows');
  assert.equal(reheatWords(long, 24, 21), null, 'warmer');
  assert.equal(reheats(null, 16, 21), false);
  assert.equal(reheats({ kind: 'past' }, 16, 21), false);
});
