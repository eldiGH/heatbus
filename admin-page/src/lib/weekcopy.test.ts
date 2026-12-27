import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import { zone } from './testing.ts';
import { BLANK, type Week, painted, withLevel } from './week.ts';
import { type Copy, WeekCopy, copyOf, copyTargets, hasPeriods } from './weekcopy.ts';

/** The week copied: 18.0 °C on Monday's night, a level 3 of 23.0 °C with no half hour. */
const WEEK: Week = painted(withLevel(withLevel(BLANK, 1, 18), 3, 23), 0, 0, 12, 1);
/** Another room's: its level 1 at 16.5 °C, its level 2 at 25.0 °C on Sunday's evening. */
const OTHER: Week = painted(withLevel(withLevel(BLANK, 1, 16.5), 2, 25), 6, 40, 48, 2);

const HALL = zone({ zone: 1, name: 'Hall', normal: 21.5, min: 5, max: 30 });
const BATH = zone({ zone: 2, name: 'Bath', normal: 21.5, min: 19, max: 30 });
const LANDING = zone({ zone: 3, name: 'Landing', unit: null, control: 'duty_cycle' });
const GARAGE = zone({ zone: 4, name: 'Garage', unit: null });

test('a week goes to every other room that heats by one', () => {
  const zones = new Map([GARAGE, LANDING, BATH, HALL].map((z) => [z.zone, z]));
  const names = (from: number) => copyTargets({ zones }, from).map(({ name }) => name);
  assert.deepEqual(names(1), ['Bath', 'Garage']);
  assert.deepEqual(names(4), ['Hall', 'Bath']);
});

test('a copy at the same temperatures is the week itself, within the room’s limits', () => {
  assert.deepEqual(copyOf(WEEK, 21.5, OTHER, 'same', HALL), WEEK, 'what the room had is replaced, its level 2 too');
  assert.deepEqual(copyOf(WEEK, 21.5, OTHER, 'same', BATH).levels.slice(0, 3), [19, null, 23]);
});

test('at each room’s own, a level it has keeps its temperature, and another is as far from its Normal as here', () => {
  // The hall is at 21.5 °C as the room copied from: its level 1 is a setback too, a level 3 it had not.
  const hall = copyOf(WEEK, 21.5, OTHER, 'own', HALL);
  assert.deepEqual(hall.cells, WEEK.cells);
  assert.deepEqual(hall.levels.slice(0, 3), [16.5, null, 23]);
  // A garage kept at 12.0 °C is not heated to 18.0 °C by night.
  const garage = { min: 5, max: 30, normal: 12 };
  assert.deepEqual(copyOf(WEEK, 21.5, BLANK, 'own', garage).levels.slice(0, 3), [8.5, null, 13.5]);
  assert.deepEqual(copyOf(WEEK, 21.5, BLANK, 'own', { ...garage, min: 10 }).levels.slice(0, 1), [10]);
});

test('a room whose level of that number is warmer than its Normal does not have it for a setback', () => {
  const evening = withLevel(BLANK, 1, 24);
  assert.deepEqual(copyOf(WEEK, 21.5, evening, 'own', HALL).levels.slice(0, 1), [18]);
});

test('a week of Normal alone has no periods, whatever levels it has', () => {
  assert.equal(hasPeriods(withLevel(BLANK, 1, 18)), false);
  assert.equal(hasPeriods(WEEK), true);
});

/** A copying whose asks the test answers, one by one. */
function bench() {
  const asked: { zone: number; week: Week | null; answer: (outcome: Outcome) => void }[] = [];
  const ask = (zone: number, week: Week | null) =>
    new Promise<Outcome>((resolve) => asked.push({ zone, week, answer: resolve }));
  const copies = new WeekCopy({ read: (zone) => ask(zone, null), write: ask });
  let rooms: ReadonlyMap<number, Copy> = new Map();
  copies.subscribe((now) => (rooms = now));
  /** Answer the oldest ask, which has to be of `zone`, and let it arrive. */
  const answer = async (of: number, outcome: Outcome): Promise<Week | null> => {
    const next = asked.shift();
    assert.equal(next?.zone, of);
    next.answer(outcome);
    await new Promise((resolve) => setImmediate(resolve));
    return next.week;
  };
  return { copies, asked, answer, room: (zone: number) => rooms.get(zone) };
}

const DONE: Outcome = { kind: 'done' };

function held(week: Week): Outcome {
  return { kind: 'done', cells: week.cells.join(''), levels: week.levels };
}

test('a room chosen has its week read, and one chosen no more is forgotten', async () => {
  const { copies, answer, room } = bench();
  void copies.choose(1);
  assert.equal(room(1)?.step, 'reading');
  await answer(1, held(OTHER));
  assert.deepEqual(room(1), { step: 'chosen', own: OTHER, of: null, error: null });
  copies.leave(1);
  assert.equal(room(1), undefined);
  void copies.choose(1);
  copies.leave(1);
  await answer(1, held(OTHER));
  assert.equal(room(1), undefined, 'an answer that comes late chooses nothing');
});

test('the rooms chosen are set one after another, each by its week of that moment', async () => {
  const { copies, asked, answer, room } = bench();
  for (const zone of [1, 2]) {
    void copies.choose(zone);
    await answer(zone, held(BLANK));
  }
  const copying = copies.copy(WEEK, 21.5, 'own', [HALL, BATH, GARAGE]);
  assert.equal(room(1)?.step, 'copying');
  assert.equal(asked.length, 1, 'one at a time');
  // Its ring made level 1 of it meanwhile.
  await answer(1, held(OTHER));
  assert.deepEqual((await answer(1, DONE))?.levels.slice(0, 3), [16.5, null, 23]);
  assert.deepEqual(room(1), { step: 'done', own: null, of: WEEK, error: null });
  copies.clear();
  assert.equal(room(2)?.step, 'copying', 'nothing is forgotten while it runs');
  await answer(2, held(BLANK));
  assert.deepEqual((await answer(2, DONE))?.levels.slice(0, 3), [19, null, 23]);
  await copying;
  assert.equal(asked.length, 0, 'the garage was not chosen');
  // What is done is chosen no more: another press sends nothing.
  await copies.copy(WEEK, 21.5, 'own', [HALL, BATH]);
  assert.equal(asked.length, 0);
  copies.clear();
  assert.equal(room(1), undefined);
});

test('a room refused stays chosen and says why, and the next is still set', async () => {
  const { copies, answer, room } = bench();
  for (const zone of [1, 2]) {
    void copies.choose(zone);
    await answer(zone, held(BLANK));
  }
  const copying = copies.copy(WEEK, 21.5, 'same', [HALL, BATH]);
  await answer(1, held(BLANK));
  await answer(1, { kind: 'refused', reason: 'unknown_zone' });
  assert.equal(room(1)?.step, 'chosen');
  assert.match(room(1)?.error ?? '', /no such room/);
  await answer(2, held(BLANK));
  await answer(2, DONE);
  await copying;
  assert.equal(room(2)?.step, 'done');
});

test('with no answer the rooms after it are not asked, and all can be tried again', async () => {
  const { copies, asked, answer, room } = bench();
  void copies.choose(1);
  await answer(1, { kind: 'lost' });
  assert.match(room(1)?.error ?? '', /not read/);
  void copies.choose(2);
  await answer(2, held(BLANK));
  const copying = copies.copy(WEEK, 21.5, 'same', [HALL, BATH]);
  await answer(1, { kind: 'lost' });
  await copying;
  assert.equal(asked.length, 0);
  assert.deepEqual([room(1)?.step, room(2)?.step, room(2)?.error], ['chosen', 'chosen', null]);
  void copies.copy(WEEK, 21.5, 'same', [HALL]);
  await answer(1, held(BLANK));
  await answer(1, DONE);
  assert.equal(room(1)?.step, 'done');
});
