import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { TimeZone } from './messages.ts';
import {
  NAMES,
  clockMinutes,
  clockText,
  dayOf,
  dayValue,
  nameOf,
  named,
  offsetText,
  offsets,
  savings,
} from './timezone.ts';

const CET: TimeZone = {
  tz_offset: 60,
  dst_save: 60,
  dst_start: 350,
  dst_start_time: 120,
  dst_end: 1050,
  dst_end_time: 180,
};

test('the firmware’s default is Central Europe', () => {
  assert.match(nameOf(CET) ?? '', /^Central Europe/);
});

test('every named time zone is known again once set, whatever was set before', () => {
  assert.equal(new Set(NAMES).size, NAMES.length);
  const odd = { ...CET, dst_save: 30, dst_start: 916, dst_end: 224, dst_end_time: 7 };
  for (const name of NAMES) {
    assert.equal(nameOf({ ...odd, ...named(name) }), name);
  }
  assert.equal(nameOf(odd), null);
  assert.deepEqual(named('Atlantis'), {});
});

/** The offset from UTC, minutes, of the IANA zone `iana` at `ms`. */
function real(iana: string, ms: number): number {
  const parts = new Intl.DateTimeFormat('en', { timeZone: iana, timeZoneName: 'longOffset' }).formatToParts(ms);
  const [, sign, h, min] =
    /GMT(?:([+-])(\d\d):(\d\d))?/.exec(parts.find((p) => p.type === 'timeZoneName')?.value ?? '') ?? [];
  return sign === undefined ? 0 : (sign === '-' ? -1 : 1) * (Number(h) * 60 + Number(min));
}

/** The UTC time, ms, of `day` in 2027 at `minutes` after midnight, `offset` minutes from UTC. */
function at(value: number, minutes: number, offset: number): number {
  const { month, week, weekday } = dayOf(value);
  const first = new Date(Date.UTC(2027, month - 1, 1)).getUTCDay();
  const days = new Date(Date.UTC(2027, month, 0)).getUTCDate();
  let date = 1 + ((weekday - first + 7) % 7) + (week - 1) * 7;
  if (date > days) date -= 7;
  return Date.UTC(2027, month - 1, date, 0, minutes - offset);
}

test('the named time zones change their clocks when the world does', () => {
  const places = {
    'Pacific Time': 'America/Los_Angeles',
    Arizona: 'America/Phoenix',
    'Mountain Time': 'America/Denver',
    'Central Time': 'America/Chicago',
    'Eastern Time': 'America/New_York',
    'Atlantic Time': 'America/Halifax',
    Brazil: 'America/Sao_Paulo',
    Iceland: 'Atlantic/Reykjavik',
    'Western Europe': 'Europe/London',
    'Central Europe': 'Europe/Warsaw',
    'Eastern Europe': 'Europe/Helsinki',
    Turkey: 'Europe/Istanbul',
    India: 'Asia/Kolkata',
    China: 'Asia/Shanghai',
    Japan: 'Asia/Tokyo',
    Queensland: 'Australia/Brisbane',
    'Eastern Australia': 'Australia/Sydney',
    'New Zealand': 'Pacific/Auckland',
  };
  assert.equal(Object.keys(places).length, NAMES.length);
  for (const [start, iana] of Object.entries(places)) {
    const zone = { ...CET, ...named(NAMES.find((name) => name.startsWith(start)) ?? '') };
    const { tz_offset: standard, dst_save: save } = zone;
    if (save === 0) {
      for (const month of [0, 6]) assert.equal(real(iana, Date.UTC(2027, month, 1)), standard, iana);
      continue;
    }
    const starts = at(zone.dst_start, zone.dst_start_time, standard);
    const ends = at(zone.dst_end, zone.dst_end_time, standard + save);
    assert.deepEqual([real(iana, starts - 1), real(iana, starts)], [standard, standard + save], iana);
    assert.deepEqual([real(iana, ends - 1), real(iana, ends)], [standard + save, standard], iana);
  }
});

test('times, offsets and days read both ways', () => {
  assert.equal(clockText(125), '02:05');
  assert.equal(clockMinutes('02:05'), 125);
  for (const bad of ['', '2:05', '24:00', '12:60']) assert.equal(clockMinutes(bad), null, bad);
  assert.equal(offsetText(-210), 'UTC−03:30');
  assert.equal(offsetText(0), 'UTC+00:00');
  assert.deepEqual(dayOf(1050), { month: 10, week: 5, weekday: 0 });
  assert.equal(dayValue(dayOf(326)), 326);
});

test('what is set is among the choices, however odd', () => {
  assert.deepEqual([offsets(60)[0], offsets(60).at(-1)], [-720, 840]);
  assert.ok(offsets(37).includes(37));
  assert.deepEqual(savings(0), [30, 60, 120]);
  assert.deepEqual(savings(45), [30, 45, 60, 120]);
});
