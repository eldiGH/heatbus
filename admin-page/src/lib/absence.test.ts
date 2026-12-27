import assert from 'node:assert/strict';
import { test } from 'node:test';

import { awayCommand, awayPlan, awayWords, isAway, listed } from './absence.ts';
import type { Away, Zone } from './messages.ts';
import { zone } from './testing.ts';
import { clockDay } from './time.ts';

const NOW = new Date(2026, 11, 27, 9, 0).getTime();
const UNTIL = new Date(2026, 11, 30, 16, 0).getTime();

const LIVING = zone({ zone: 0, name: 'Living room' });
const BATH = zone({ zone: 1, name: 'Bath', min: 18 });
const KITCHEN = zone({ zone: 2, name: 'Kitchen', stale: true });
const HALL = zone({ zone: 3, name: 'Hall', unit: null, control: 'duty_cycle' });

function house(...zones: Zone[]) {
  return { zones: new Map(zones.map((z) => [z.zone, z])) };
}

function away(change: Partial<Away> = {}): Away {
  return { type: 'away', value: 15, until: UNTIL, rooms: [], waiting: [], ...change };
}

test('rooms are listed as in a sentence', () => {
  assert.equal(listed([LIVING]), 'Living room');
  assert.equal(listed([LIVING, BATH]), 'Living room and Bath');
  assert.equal(listed([LIVING, BATH, HALL]), 'Living room, Bath and Hall');
});

test('before it is set, the rooms it is not that temperature in are named', () => {
  assert.deepEqual(awayPlan(house(LIVING, BATH, HALL), 15, null), [
    'By their own limits: Bath 18.0°.',
    'Hall has no room unit and keeps its duty cycle.',
  ]);
  assert.deepEqual(awayPlan(house(LIVING, BATH), 18, null), []);
});

test('an end more than a day off is told that floors warm slowly, where a room would be colder than its normal', () => {
  const end = (minutes: number) => ({ kind: 'ok', minutes, at: NOW + minutes * 60_000 }) as const;
  assert.match(awayPlan(house(LIVING), 15, end(4320))[0] ?? '', /half a day earlier/);
  assert.deepEqual(awayPlan(house(LIVING), 15, end(600)), []);
  assert.deepEqual(awayPlan(house(LIVING), 21.5, end(4320)), []);
  assert.deepEqual(awayPlan(house(zone({ ...LIVING, min: 21.5 })), 15, end(4320)), [
    'By their own limits: Living room 21.5°.',
  ]);
});

test('while it runs, its end and the rooms that differ are said, at what they heat to', () => {
  const told = [zone({ ...LIVING, setpoint: 15 }), zone({ ...BATH, setpoint: 18 }), HALL];
  const said = awayWords(away({ rooms: [0, 1] }), house(...told), NOW);
  assert.equal(said.title, `Away at 15.0° until ${clockDay(UNTIL, NOW)}`);
  assert.deepEqual(said.rooms, ['At a temperature of their own: Bath 18.0°.', 'Hall keeps its duty cycle.']);
});

test('a room changed at the wall while it runs is said at that temperature, over its limit', () => {
  const turned = zone({ ...BATH, setpoint: 18.5 });
  assert.deepEqual(awayWords(away({ rooms: [1] }), house(turned), NOW).rooms, [
    'At a temperature of their own: Bath 18.5°.',
  ]);
});

test('a room whose unit is silent gets it later, and one told a moment ago is not mentioned', () => {
  const said = awayWords(away({ waiting: [0, 2] }), house(LIVING, KITCHEN), NOW);
  assert.deepEqual(said.rooms, ['Kitchen gets it once its unit answers.']);
});

test('a room with an end of its own left it', () => {
  assert.deepEqual(awayWords(away({ rooms: [0] }), house(zone({ ...LIVING, setpoint: 15 }), BATH), NOW).rooms, [
    'Bath left it, and goes its own way.',
  ]);
});

test('ended, only the rooms that have not heard of it are named', () => {
  const said = awayWords(away({ until: null, waiting: [0, 2] }), house(LIVING, KITCHEN), NOW);
  assert.deepEqual(said, { title: null, rooms: ['Kitchen hears that Away has ended once its unit answers.'] });
  assert.deepEqual(awayWords(away({ until: null }), house(LIVING), NOW), { title: null, rooms: [] });
});

test('a room is away while it follows it', () => {
  const held = zone({ zone: 0, hold: { until: UNTIL, then: 21 } });
  assert.equal(isAway(away({ rooms: [0] }), held), true);
  assert.equal(isAway(away({ rooms: [1] }), held), false);
  assert.equal(isAway(away({ until: null, rooms: [0] }), held), false);
  assert.equal(isAway(null, held), false);
});

test('it is asked for with its length, and not without an end', () => {
  assert.deepEqual(awayCommand(15, { kind: 'ok', minutes: 90, at: UNTIL }), { type: 'away', value: 15, minutes: 90 });
  assert.equal(awayCommand(15, { kind: 'past' }), null);
  assert.equal(awayCommand(15, null), null);
});
