import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import {
  BLANK,
  CELLS,
  DAY_CELLS,
  LEVELS,
  NORMAL,
  NO_CHANGES,
  ROOM_WEEK,
  type Week,
  WeekEditor,
  type WeekState,
  changeWords,
  clockOf,
  copied,
  decodeChanges,
  decodeWeek,
  freeLevel,
  keyed,
  levelValue,
  levelsInUse,
  moved,
  newValue,
  painted,
  periods,
  roomFor,
  sameWeek,
  valueAt,
  weekCommand,
  withLevel,
  withoutLevel,
} from './week.ts';
import { SAID_MS } from './said.ts';
import { clock } from './time.ts';

// As `heatbus_node::admin::feed`'s tests and the simulated house's send them.
const EMPTY_CELLS = '0'.repeat(CELLS);
const NO_LEVELS = [null, null, null, null, null, null, null];

/** A week of levels 1 at 18.0 °C, 2 at 21.5 °C and 3 at 23.0 °C, with nothing painted. */
const LEVELLED: Week = withLevel(withLevel(withLevel(BLANK, 1, 18), 2, 21.5), 3, 23);

/** What a `read_week` answers with for `week`. */
function answer(week: Week): Outcome {
  return { kind: 'done', cells: week.cells.join(''), levels: week.levels };
}

test('a week is read from the root’s cells and levels, and written back the same', () => {
  assert.deepEqual(decodeWeek(EMPTY_CELLS, NO_LEVELS), BLANK);
  // Tuesday 06:00 to 07:00 on level 1, as the root's test sets it; and the week's ends on level 7.
  const levels = [21, null, null, null, null, null, 16.5];
  const week = painted(painted(painted({ ...BLANK, levels }, 1, 12, 14, 1), 0, 0, 1, 7), 6, 47, 48, 7);
  const command = weekCommand(2, week);
  assert.deepEqual(command, { type: 'week', zone: 2, cells: week.cells.join(''), level_1: 21, level_7: 16.5 });
  const { cells } = command as { cells: string };
  assert.deepEqual([cells.length, cells[0], cells[60], cells[62], cells[335]], [CELLS, '7', '1', '0', '7']);
  assert.deepEqual(decodeWeek(cells, levels), week);
  assert.deepEqual(weekCommand(0, BLANK), { type: 'week', zone: 0, cells: EMPTY_CELLS });
});

test('cells or levels that are no week are refused', () => {
  assert.equal(decodeWeek('', NO_LEVELS), null);
  assert.equal(decodeWeek(EMPTY_CELLS.slice(4), NO_LEVELS), null);
  assert.equal(decodeWeek(`${EMPTY_CELLS}0000`, NO_LEVELS), null);
  assert.equal(decodeWeek(EMPTY_CELLS.replace('0', '8'), NO_LEVELS), null);
  assert.equal(decodeWeek(EMPTY_CELLS.replace('0', '/'), NO_LEVELS), null);
  assert.equal(decodeWeek(EMPTY_CELLS, undefined), null, 'a root before levels');
  assert.equal(decodeWeek(EMPTY_CELLS, NO_LEVELS.slice(1)), null);
  assert.equal(decodeWeek(EMPTY_CELLS, [4.9, ...NO_LEVELS.slice(1)]), null);
  assert.equal(decodeWeek(EMPTY_CELLS, ['21', ...NO_LEVELS.slice(1)]), null);
});

test('a half hour of a level not in use is Normal’s, as on the root', () => {
  const week = decodeWeek(EMPTY_CELLS.replace('0', '3').replace('0', '1'), [18, ...NO_LEVELS.slice(1)]);
  assert.deepEqual(week?.cells.slice(0, 3), [NORMAL, 1, NORMAL]);
});

test('a level comes into use with its temperature, and one removed leaves its half hours Normal', () => {
  assert.deepEqual(levelsInUse(BLANK), []);
  assert.equal(freeLevel(BLANK), 1);
  assert.deepEqual(levelsInUse(LEVELLED), [1, 2, 3]);
  assert.deepEqual(
    [1, 2, 3, 4, NORMAL].map((level) => levelValue(LEVELLED, level)),
    [18, 21.5, 23, null, null],
  );
  assert.equal(freeLevel(LEVELLED), 4);
  const week = painted(painted(LEVELLED, 0, 0, 12, 1), 0, 12, 16, 2);
  const without = withoutLevel(week, 1);
  assert.deepEqual(periods(without, 0), [{ from: 12, to: 16, level: 2 }]);
  assert.deepEqual(levelsInUse(without), [2, 3], 'the others keep their numbers, and so their colours');
  assert.equal(freeLevel(without), 1);
  assert.equal(levelValue(withLevel(week, 2, 22), 2), 22);
  assert.deepEqual(withLevel(week, 2, 22).cells, week.cells, 'a new temperature moves no half hour');
  const full = [1, 2, 3, 4, 5, 6, 7].reduce((all, level) => withLevel(all, level, 15 + level), BLANK);
  assert.equal(freeLevel(full), null);
});

test('a day’s periods are its stretches on one level', () => {
  let week = painted(LEVELLED, 2, 0, 12, 1);
  week = painted(week, 2, 12, 16, 2);
  week = painted(week, 2, 44, 48, 1);
  assert.deepEqual(periods(week, 2), [
    { from: 0, to: 12, level: 1 },
    { from: 12, to: 16, level: 2 },
    { from: 44, to: 48, level: 1 },
  ]);
  assert.deepEqual(periods(week, 1), [], 'the day before is its own');
  assert.deepEqual(periods(week, 3), []);
  // A day full of one level, and one that ends where the next begins on the same level.
  assert.deepEqual(periods(painted(LEVELLED, 6, 0, 48, 3), 6), [{ from: 0, to: 48, level: 3 }]);
  const across = painted(painted(LEVELLED, 0, 40, 48, 1), 1, 0, 12, 1);
  assert.deepEqual(periods(across, 0), [{ from: 40, to: 48, level: 1 }]);
  assert.deepEqual(periods(across, 1), [{ from: 0, to: 12, level: 1 }]);
});

test('a period keeps its key while it is edited', () => {
  const day = (...all: [from: number, to: number][]) => all.map(([from, to]) => ({ from, to, level: 1 }));
  const keys = (list: readonly { key: number }[]) => list.map(({ key }) => key);
  const first = keyed([], day([0, 12], [20, 24]));
  assert.deepEqual(keys(first), [0, 1]);
  assert.deepEqual(keys(keyed(first, day([0, 10], [18, 24]))), [0, 1], 'an end moved, and a start');
  assert.deepEqual(keys(keyed(first, day([20, 24]))), [1], 'the first removed');
  assert.deepEqual(keys(keyed(first, day([0, 12], [14, 16], [20, 24]))), [0, 2, 1], 'one added between');
  assert.deepEqual(keys(keyed(first, day([0, 5], [6, 12], [20, 24]))), [0, 2, 1], 'one cut in two');
});

test('painting stays within its day, and Normal erases', () => {
  const week = painted(LEVELLED, 3, -5, 99, 2);
  assert.deepEqual(periods(week, 3), [{ from: 0, to: 48, level: 2 }]);
  assert.equal(week.cells.filter((cell) => cell !== NORMAL).length, DAY_CELLS);
  assert.ok(sameWeek(painted(week, 3, 0, 48, NORMAL), LEVELLED));
  assert.ok(!sameWeek(LEVELLED, BLANK), 'the levels are part of a week');
});

test('a period moved leaves its old cells Normal and takes its new ones', () => {
  const week = painted(painted(LEVELLED, 0, 12, 16, 2), 0, 20, 24, 1);
  const [first] = periods(week, 0);
  assert.ok(first);
  // Its end pulled later, over the next period's start; then its level alone.
  const longer = moved(week, 0, first, { ...first, to: 22 });
  assert.deepEqual(periods(longer, 0), [
    { from: 12, to: 22, level: 2 },
    { from: 22, to: 24, level: 1 },
  ]);
  const other = moved(week, 0, first, { ...first, level: 3 });
  assert.deepEqual(periods(other, 0)[0], { from: 12, to: 16, level: 3 });
  const later = moved(week, 0, first, { from: 14, to: 18, level: 2 });
  assert.deepEqual(periods(later, 0)[0], { from: 14, to: 18, level: 2 });
});

test('a day is copied to others, whole', () => {
  let week = painted(LEVELLED, 0, 0, 12, 1);
  week = painted(week, 4, 20, 30, 3);
  const copy = copied(week, 0, [1, 4]);
  assert.deepEqual(periods(copy, 1), periods(week, 0));
  assert.deepEqual(periods(copy, 4), periods(week, 0), 'what the day held is gone');
  assert.deepEqual(periods(copy, 2), []);
  assert.deepEqual(periods(copy, 0), periods(week, 0));
  assert.deepEqual(copy.levels, week.levels);
});

test('a cell’s time', () => {
  assert.deepEqual([0, 1, 13, 47, 48].map(clockOf), ['00:00', '00:30', '06:30', '23:30', '24:00']);
});

test('a new period goes where the day has room', () => {
  assert.deepEqual(roomFor(BLANK, 0), { from: 0, to: 12 });
  const night = painted(LEVELLED, 0, 0, 12, 1);
  assert.deepEqual(roomFor(night, 0), { from: 12, to: 16 });
  assert.deepEqual(roomFor(painted(LEVELLED, 0, 40, 46, 1), 0), { from: 46, to: 48 });
  // Its last period ends the day: the longest empty stretch.
  const evening = painted(painted(LEVELLED, 0, 2, 4, 1), 0, 44, 48, 1);
  assert.deepEqual(roomFor(evening, 0), { from: 4, to: 8 });
  assert.deepEqual(roomFor(painted(painted(LEVELLED, 0, 0, 20, 1), 0, 22, 48, 2), 0), { from: 20, to: 22 });
  assert.equal(roomFor(painted(LEVELLED, 0, 0, 48, 1), 0), null);
});

test('a new level starts as a setback that no level has yet', () => {
  assert.equal(newValue(BLANK, 21.5, 5, 30), 19.5);
  assert.equal(newValue(BLANK, 21.3, 5, 30), 19.5);
  assert.equal(newValue(BLANK, 19, 18, 30), 18);
  assert.equal(newValue(withLevel(BLANK, 1, 19.5), 21.5, 5, 30), 19, 'a half degree further');
  assert.equal(newValue(withLevel(BLANK, 1, 18), 19, 18, 30), 18, 'nothing lower in the room’s limits');
  assert.equal(newValue(BLANK, 20, 20, 30), 20);
});

/** An editor with fake time and a root the test answers for. */
class World {
  now = 0;
  /** The root's week. */
  week: Week = BLANK;
  reads = 0;
  written: Week[] = [];
  /** What the root answers a write with; a test sets `hold` to answer by hand. */
  outcome: Outcome = { kind: 'done' };
  hold: ((outcome: Outcome) => void)[] | null = null;
  /** What the root answers a read with, in place of its week. */
  readOutcome: Outcome | null = null;
  timers: { at: number; f: () => void; live: boolean }[] = [];
  state!: WeekState;
  editor = new WeekEditor<Week>(
    {
      read: () => {
        this.reads += 1;
        return this.#answer(this.readOutcome ?? answer(this.week));
      },
      write: (week) => {
        this.written.push(week);
        if (this.outcome.kind === 'done') this.week = week;
        return this.#answer(this.outcome);
      },
      after: (ms, f) => {
        const timer = { at: this.now + ms, f, live: true };
        this.timers.push(timer);
        return () => {
          timer.live = false;
        };
      },
    },
    ROOM_WEEK,
  );

  constructor() {
    this.editor.subscribe((state) => {
      this.state = state;
    });
  }

  #answer(outcome: Outcome): Promise<Outcome> {
    const hold = this.hold;
    if (!hold) return Promise.resolve(outcome);
    return new Promise((resolve) => {
      hold.push(() => {
        resolve(outcome);
      });
    });
  }

  /** Let what was answered arrive. */
  async settle(): Promise<void> {
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  }

  async pass(ms: number): Promise<void> {
    this.now += ms;
    for (const timer of this.timers) {
      if (timer.live && timer.at <= this.now) {
        timer.live = false;
        timer.f();
      }
    }
    await this.settle();
  }
}

const NIGHT: Week = painted(LEVELLED, 0, 0, 12, 1);

test('the week is read when the feed first tells of the zone, and again when its number moves', async () => {
  const w = new World();
  assert.equal(w.state.saved, null);
  w.editor.feed(0, true);
  assert.equal(w.state.busy, 'reading');
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.busy, w.reads], [BLANK, null, 1]);
  w.editor.feed(0, true);
  await w.settle();
  assert.equal(w.reads, 1, 'the same number: nothing new');
  w.week = NIGHT;
  w.editor.feed(1, true);
  assert.equal(w.state.busy, null, 'the week shown stays while it is read again');
  await w.settle();
  assert.deepEqual([w.state.saved, w.reads], [NIGHT, 2]);
});

test('a feed lost and back reads the week again, whatever its number', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.feed(0, false);
  w.week = NIGHT;
  w.editor.feed(0, true);
  await w.settle();
  assert.deepEqual([w.state.saved, w.reads], [NIGHT, 2]);
});

test('nothing is read without a zone or a live feed', async () => {
  const w = new World();
  w.editor.feed(null, true);
  w.editor.feed(3, false);
  await w.settle();
  assert.deepEqual([w.reads, w.state.busy], [0, null]);
});

test('a read that fails is said, and tried again when asked', async () => {
  const w = new World();
  w.readOutcome = { kind: 'lost' };
  w.editor.feed(0, true);
  await w.settle();
  assert.match(w.state.error ?? '', /not read/);
  assert.equal(w.state.saved, null);
  w.editor.edit(NIGHT);
  assert.equal(w.state.draft, null, 'nothing to edit before the week is known');
  w.readOutcome = { kind: 'done' };
  w.editor.retry();
  await w.settle();
  assert.match(w.state.error ?? '', /no week/);
  w.readOutcome = null;
  w.editor.retry();
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.error, w.reads], [BLANK, null, 3]);
});

test('an edit is a draft until saved, and back at the root’s week it is none', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.edit(NIGHT);
  assert.deepEqual([w.state.draft, w.state.saved], [NIGHT, BLANK]);
  w.editor.edit(BLANK);
  assert.equal(w.state.draft, null);
  w.editor.edit(NIGHT);
  w.editor.discard();
  assert.equal(w.state.draft, null);
  assert.deepEqual(w.written, []);
});

test('a save sends the whole week, and is said for a while', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.edit(NIGHT);
  const saving = w.editor.save();
  assert.equal(w.state.busy, 'saving');
  await saving;
  assert.deepEqual(w.written, [NIGHT]);
  assert.deepEqual([w.state.saved, w.state.draft, w.state.busy, w.state.said], [NIGHT, null, null, { kind: 'there' }]);
  // The zone's number moves with it: read again, the same.
  w.editor.feed(1, true);
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.overtaken, w.state.said], [NIGHT, false, { kind: 'there' }]);
  await w.pass(SAID_MS);
  assert.equal(w.state.said, null);
  await w.editor.save();
  assert.equal(w.written.length, 1, 'nothing to save');
});

test('a save refused or unanswered keeps the draft and says why', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.edit(NIGHT);
  w.outcome = { kind: 'refused', reason: 'invalid_payload' };
  await w.editor.save();
  assert.deepEqual([w.state.draft, w.state.saved, w.state.said], [NIGHT, BLANK, null]);
  assert.match(w.state.error ?? '', /does not take/);
  w.outcome = { kind: 'lost' };
  await w.editor.save();
  assert.match(w.state.error ?? '', /No answer/);
  w.outcome = { kind: 'done' };
  await w.editor.save();
  assert.deepEqual([w.state.draft, w.state.saved, w.state.error], [null, NIGHT, null]);
});

test('what is edited while a save is on its way stays a draft', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.edit(NIGHT);
  w.hold = [];
  const saving = w.editor.save();
  const more = painted(NIGHT, 1, 0, 12, 1);
  w.editor.edit(more);
  void w.editor.save();
  assert.equal(w.written.length, 1, 'one save at a time');
  w.hold.shift()?.({ kind: 'done' });
  await saving;
  assert.deepEqual([w.state.saved, w.state.draft], [NIGHT, more]);
});

test('a week changed elsewhere under a draft is said, and the draft kept', async () => {
  const w = new World();
  w.editor.feed(0, true);
  await w.settle();
  w.editor.edit(NIGHT);
  const other = painted(LEVELLED, 5, 10, 20, 3);
  w.week = other;
  w.editor.feed(1, true);
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.draft, w.state.overtaken], [other, NIGHT, true]);
  await w.editor.save();
  assert.deepEqual([w.state.saved, w.state.draft, w.state.overtaken], [NIGHT, null, false]);
  // Changed elsewhere to what the draft is: no draft is left.
  w.editor.edit(other);
  w.week = other;
  w.editor.feed(3, true);
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.draft, w.state.overtaken], [other, null, false]);
});

test('a number that moves during a read is read again', async () => {
  const w = new World();
  w.hold = [];
  w.editor.feed(0, true);
  w.editor.feed(0, true);
  assert.equal(w.reads, 1, 'one read for one number');
  w.week = NIGHT;
  w.editor.feed(1, true);
  assert.equal(w.reads, 2);
  w.hold.shift()?.({ kind: 'done' });
  w.hold.shift()?.({ kind: 'done' });
  await w.settle();
  assert.deepEqual(w.state.saved, NIGHT);
});

test('the levels\u2019 last changes are read as the root tells them, and what is not one is nothing noted', () => {
  const told = [['wall', '2026-12-27T20:14:05Z'], null, ['page', null], ['radio', '2026-12-27T20:14:05Z'], 7];
  const changes = decodeChanges(told);
  assert.equal(changes.length, LEVELS);
  assert.deepEqual(changes[0], { by: 'wall', at: Date.UTC(2026, 11, 27, 20, 14, 5) });
  assert.deepEqual(changes.slice(1, 5), [null, { by: 'page', at: null }, null, null]);
  assert.deepEqual(decodeChanges(undefined), NO_CHANGES);
  assert.deepEqual(decodeChanges('wall'), NO_CHANGES);
});

test('a level\u2019s last change is worded by where it came from, with its hour and its day where that is another', () => {
  const at = new Date(2026, 11, 27, 21, 14).getTime();
  const hour = clock(at);
  assert.equal(changeWords({ by: 'wall', at }, at + 60_000), `at the wall, ${hour}`);
  assert.equal(changeWords({ by: 'mqtt', at }, null), `over MQTT, ${hour}`);
  assert.equal(changeWords({ by: 'bus', at: null }, at), 'over the bus');
  assert.match(changeWords({ by: 'page', at }, at + 3 * 86_400_000), /^on this page, .+ on .+27/);
});

test('what a week applies at a time is its level’s temperature there, by this browser’s clock', () => {
  // Monday 28.12.2026, its night on level 1 until 06:00, and Sunday’s last half hour on level 2.
  const week = painted(painted(LEVELLED, 0, 0, 12, 1), 6, 47, 48, 2);
  const at = (day: number, hour: number, minute: number) => new Date(2026, 11, day, hour, minute).getTime();
  assert.equal(valueAt(week, 20, at(28, 5, 59)), levelValue(week, 1));
  assert.equal(valueAt(week, 20, at(28, 6, 0)), 20);
  assert.equal(valueAt(week, 20, at(27, 23, 30)), levelValue(week, 2));
  assert.equal(valueAt(week, 20, at(27, 23, 29)), 20);
});

test('a level the week names and has no temperature for is told, as a shared week may leave one', async () => {
  const b = new World();
  b.readOutcome = {
    kind: 'done',
    cells: '13'.repeat(4) + '0'.repeat(CELLS - 8),
    levels: [18, null, 20, null, null, null, null],
  };
  b.editor.feed(1, true);
  await b.settle();
  assert.deepEqual(b.state.bare, []);
  b.readOutcome = { ...b.readOutcome, levels: [18, null, null, null, null, null, null] };
  b.editor.feed(2, true);
  await b.settle();
  assert.deepEqual(b.state.bare, [3]);
});
