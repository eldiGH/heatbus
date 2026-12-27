import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import { parse } from './messages.ts';
import {
  RoomWeeks,
  type SharedShape,
  changedLevels,
  decodeSharedWeeks,
  followCommand,
  followed,
  joined,
  leaving,
  levelsCommand,
  levelsFor,
  levelsOf,
  noSharedWeek,
  saveShared,
  setInAll,
  shapeOf,
  sharedWeekCommand,
} from './shared.ts';
import { zone } from './testing.ts';
import { BLANK, type Week, type WeekState, painted, withLevel } from './week.ts';

const NONE = Array.from({ length: 6 }, () => null);
/** As `heatbus_node::admin::feed`'s tests have it. */
const WEEKS = [{ name: 'Nights', shape: 3, rooms: [0, 47] }, { name: 'Work', shape: 0, rooms: [] }, ...NONE];

/** Level 1 on Monday's night, level 3 on its evening. */
const SHAPE: SharedShape = {
  name: 'Ours',
  cells: painted(painted(BLANK, 0, 0, 12, 1), 0, 40, 48, 3).cells,
};

const HALL = zone({ zone: 1, name: 'Hall', normal: 21, min: 5, max: 30 });
const BATH = zone({ zone: 2, name: 'Bath', normal: 23, min: 22, max: 30 });

function answer(week: Week): Outcome {
  return { kind: 'done', cells: week.cells.join(''), levels: week.levels };
}

/** A root whose rooms have the weeks `own`; `refuses` says which ask it refuses. */
function root(own: ReadonlyMap<number, Week>, refuses: (command: Command) => boolean = () => false) {
  const sent: Command[] = [];
  const ask = (command: Command): Promise<Outcome> => {
    if (refuses(command)) return Promise.resolve({ kind: 'refused', reason: 'invalid_payload' });
    if (command.type === 'read_week') return Promise.resolve(answer(own.get(command.zone) ?? BLANK));
    sent.push(command);
    return Promise.resolve({ kind: 'done' });
  };
  return { ask, sent };
}

test('the root’s weeks are read, and which one a room follows', () => {
  const message = parse(JSON.stringify({ type: 'weeks', weeks: WEEKS }));
  assert.deepEqual(message, { type: 'weeks', weeks: WEEKS });
  assert.equal(followed(WEEKS, 47), 0);
  assert.equal(followed(WEEKS, 1), null);
  assert.equal(followed(null, 0), null);
  for (const wrong of [null, [], WEEKS.slice(1), [{ name: 'x', shape: 0 }, null, ...NONE], [1, null, ...NONE]]) {
    assert.equal(decodeSharedWeeks(wrong), null);
  }
});

test('a shared week goes to the root and comes back the same, and one of no name takes it away', () => {
  const command = sharedWeekCommand(2, SHAPE);
  assert.ok(command.type === 'shared_week');
  assert.equal(atob(command.name), `Ours${'\0'.repeat(20)}`);
  assert.deepEqual(shapeOf({ kind: 'done', cells: command.cells ?? '' }, 'Ours'), SHAPE);
  assert.equal(shapeOf({ kind: 'done', cells: '012' }, 'Ours'), null);
  assert.deepEqual(noSharedWeek(2), { type: 'shared_week', week: 2, name: btoa('\0'.repeat(24)) });
});

test('a room keeps the temperatures it has, and is offered two degrees under Normal for the others', () => {
  assert.deepEqual(levelsOf(SHAPE), [1, 3]);
  const own = withLevel(withLevel(BLANK, 1, 16.5), 2, 19);
  assert.deepEqual(levelsFor(SHAPE, own, HALL), [
    { level: 1, value: 16.5, had: true },
    { level: 3, value: 19, had: false },
  ]);
  // Two that are new are not the same, and stay within the room's limits.
  assert.deepEqual(
    levelsFor(SHAPE, BLANK, HALL).map(({ value }) => value),
    [19, 18.5],
  );
  assert.deepEqual(
    levelsFor(SHAPE, BLANK, BATH).map(({ value }) => value),
    [22, 22],
  );
});

test('a room that begins to follow has the week’s levels and no other', () => {
  const own = withLevel(withLevel(BLANK, 1, 16.5), 2, 19);
  const command = followCommand(1, 4, joined(levelsFor(SHAPE, own, HALL), own));
  assert.deepEqual(command, { type: 'follow', zone: 1, week: 4, level_1: 16.5, level_2: null, level_3: 19 });
  assert.deepEqual(leaving(SHAPE, own), [{ level: 2, value: 19 }], 'told before it goes');
  assert.deepEqual(followCommand(1, null), { type: 'follow', zone: 1, week: null });
  assert.deepEqual([...changedLevels(own, withLevel(own, 2, 20))], [[2, 20]]);
});

test('a room with no temperature for a level is given one before its shared week has the level', async () => {
  const has = withLevel(withLevel(BLANK, 1, 16), 3, 24);
  const { ask, sent } = root(
    new Map([
      [1, has],
      [2, withLevel(BLANK, 1, 22.5)],
    ]),
  );
  assert.deepEqual(await saveShared(ask, 5, SHAPE, [HALL, BATH]), { kind: 'done' });
  assert.deepEqual(sent, [levelsCommand(2, new Map([[3, 22]])), sharedWeekCommand(5, SHAPE)]);
});

test('where a room was not given its temperature, the shared week is not changed', async () => {
  const { ask, sent } = root(new Map(), (command) => command.type === 'levels');
  assert.equal((await saveShared(ask, 5, SHAPE, [HALL])).kind, 'refused');
  const silent = root(new Map(), (command) => command.type === 'read_week');
  assert.equal((await saveShared(silent.ask, 5, SHAPE, [HALL])).kind, 'refused');
  assert.deepEqual([...sent, ...silent.sent], []);
  // Of Normal alone, no room needs anything.
  await saveShared(silent.ask, 5, { name: 'Flat', cells: BLANK.cells }, [HALL]);
  assert.equal(silent.sent.length, 1);
});

test('a level is set in every room within its limits, up to the first that does not take it', async () => {
  const { ask, sent } = root(new Map());
  assert.deepEqual(await setInAll(ask, 1, 18, [HALL, BATH]), { outcome: { kind: 'done' }, room: null });
  await setInAll(ask, 0, 21.5, [HALL]);
  assert.deepEqual(sent, [
    { type: 'levels', zone: 1, level_1: 18 },
    { type: 'levels', zone: 2, level_1: 22 },
    { type: 'normal', zone: 1, value: 21.5 },
  ]);
  const refusing = root(new Map(), (command) => 'zone' in command && command.zone === 1);
  assert.equal((await setInAll(refusing.ask, 1, 18, [HALL, BATH])).room, HALL);
  assert.deepEqual(refusing.sent, []);
});

test('the rooms’ weeks are read as each changes, and one that follows no more is forgotten', async () => {
  const own = new Map([[1, withLevel(BLANK, 1, 18)]]);
  const reads: number[] = [];
  const weeks = new RoomWeeks((zone) => {
    reads.push(zone);
    return Promise.resolve(answer(own.get(zone) ?? BLANK));
  });
  let states: ReadonlyMap<number, WeekState> = new Map();
  weeks.subscribe((now) => (states = now));
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  weeks.feed([HALL, BATH], true);
  await settle();
  assert.deepEqual(reads, [1, 2]);
  assert.equal(states.get(1)?.saved?.levels[0], 18);
  own.set(1, withLevel(BLANK, 1, 17));
  weeks.feed([{ ...HALL, week: 9 }], true);
  await settle();
  assert.deepEqual(reads, [1, 2, 1]);
  assert.deepEqual([...states.keys()], [1]);
  assert.equal(states.get(1)?.saved?.levels[0], 17);
});
