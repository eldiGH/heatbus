import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { encode } from './control.ts';
import {
  glassChoices,
  roomForm,
  roomNameError,
  roomTaken,
  wallChoices,
  wallEnd,
  wallRange,
  zoneSettings,
} from './settings.ts';
import { zone } from './testing.ts';

test('a room’s form is its zone’s settings', () => {
  const form = roomForm(zone({ name: null, min: 16, max: 24 }));
  const guard = { guard: true, guardMargin: 5, guardMax: 22 };
  assert.deepEqual(form, { name: '', min: 16, max: 24, ...guard, wallHold: 0, wallMin: null, wallMax: null });
  assert.equal(roomTaken({ ...form, name: ' Hall ' }).name, 'Hall');
});

test('only what changed is in the message, under the root’s names', () => {
  assert.equal(encode(4, zoneSettings(3, { min: 16.5 })), '{"type":"zone_settings","zone":3,"min":16.5,"id":4}');
  const all = zoneSettings(3, { name: 'Łazienka, "dół"', guard: false, guardMargin: 4, guardMax: 21 });
  assert.deepEqual([all.guard, all.guard_margin, all.guard_max], [false, 4, 21]);
  const wall = zoneSettings(3, { wallHold: 7200, wallMin: 18.5, wallMax: null });
  assert.deepEqual(wall, { type: 'zone_settings', zone: 3, wall_hold: 7200, wall_min: 18.5, wall_max: 'default' });
  assert.equal(all.name?.length, 32, '`feed::NAME_CHARS`');
  const bytes = Uint8Array.from(atob(all.name), (c) => c.charCodeAt(0));
  assert.equal(new TextDecoder().decode(bytes).replaceAll('\0', ''), 'Łazienka, "dół"');
  assert.equal(zoneSettings(3, { name: '' }).name, 'A'.repeat(32), 'a name cleared');
});

test('a change at the wall stays or goes back, after the length set whatever it is', () => {
  const usual = wallChoices(0);
  assert.deepEqual(usual.slice(0, 3), [
    [0, 'Stays'],
    [1800, 'Goes back after 30 min'],
    [3600, 'Goes back after 1 h'],
  ]);
  assert.deepEqual(wallChoices(7200), usual);
  assert.deepEqual(wallChoices(5400)[3], [5400, 'Goes back after 1 h 30 min']);
  assert.deepEqual(wallChoices(65534).at(-1), [65534, 'Goes back after 18 h 12 min 14 s']);
});

test('the wall sets within the room’s limits, and follows them until it has a range of its own', () => {
  const form = roomForm(zone({ min: 16, max: 24 }));
  assert.deepEqual(wallRange(form), [16, 24]);
  assert.deepEqual(wallEnd(form, 'wallMin', 18), { wallMin: 18 });
  assert.deepEqual(wallRange({ ...form, wallMin: 18, wallMax: 22 }), [18, 22]);
  assert.deepEqual(wallEnd({ ...form, wallMax: 22 }, 'wallMax', 24), { wallMax: null }, 'as high as the room');
  assert.deepEqual(wallEnd(form, 'wallMin', 16), { wallMin: null });
  assert.deepEqual(wallRange({ ...form, max: 20, wallMin: 18, wallMax: 22 }), [18, 20], 'the room’s limits win');
  assert.deepEqual(wallRange({ ...form, max: 17, wallMin: 18, wallMax: 22 }), [17, 17]);
});

test('a room without a unit keeps a name', () => {
  assert.equal(roomNameError('', zone({ unit: '1' })), null);
  assert.match(roomNameError(' ', zone({ unit: null })) ?? '', /needs a name/);
  assert.match(roomNameError('ł'.repeat(13), zone()) ?? '', /Too long/);
});

/** The values' names of the enum `name` in the register map. */
function named(name: string): string[] {
  const spec = readFileSync(new URL('../../../spec/registers.toml', import.meta.url), 'utf8');
  const [, from] = spec.split(`[[enum]]\nname = "${name}"\n`);
  const values = from?.split('\n]')[0] ?? '';
  return [...values.matchAll(/\{ name = "(\w+)"/g)].map(([, value]) => value ?? '');
}

test('the glass’s choices are the register map’s values, every one', () => {
  const choices = glassChoices('english');
  const enums = {
    language: 'Language',
    clock_show: 'ClockShow',
    time_format: 'TimeFormat',
    date_format: 'DateFormat',
    accent: 'Accent',
  } as const;
  for (const [setting, name] of Object.entries(enums)) {
    const offered = choices[setting as keyof typeof enums].map(([value]) => value);
    assert.ok(offered.length > 0);
    assert.deepEqual([...offered].sort(), named(name).sort(), setting);
  }
  assert.equal(glassChoices('polish').date_format[1]?.[1], 'CZ 10 GRU');
});
