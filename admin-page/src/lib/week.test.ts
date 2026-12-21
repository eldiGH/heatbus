import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import {
  BLANK,
  CELLS,
  DAY_CELLS,
  type Week,
  WeekEditor,
  type WeekState,
  clockOf,
  copied,
  decodeWeek,
  encodeWeek,
  moved,
  newValue,
  painted,
  keyed,
  periods,
  roomFor,
  sameWeek,
} from './week.ts';
import { SAID_MS } from './said.ts';

// As `heatbus_node::admin::feed`'s tests and the simulated house's send them.
const EMPTY_CELLS = '/'.repeat(448);
const ALL_24_CELLS = 'vr6+'.repeat(112);

test('a week is read from the root’s cells and written back the same', () => {
  assert.deepEqual(decodeWeek(EMPTY_CELLS), BLANK);
  const warm = decodeWeek(ALL_24_CELLS);
  assert.equal(warm?.length, CELLS);
  assert.ok(warm.every((cell) => cell === 24));
  assert.equal(encodeWeek(warm), ALL_24_CELLS);
  assert.equal(encodeWeek(BLANK), EMPTY_CELLS);
  // Tuesday 06:00 to 07:00 at 21.0 °C, as the root's test sets it; and the range's ends.
  const week = painted(painted(painted(BLANK, 1, 12, 14, 21), 0, 0, 1, 5), 6, 47, 48, 30);
  assert.deepEqual(decodeWeek(encodeWeek(week)), week);
  const bytes = atob(encodeWeek(week));
  assert.deepEqual(
    [bytes.charCodeAt(0), bytes.charCodeAt(60), bytes.charCodeAt(62), bytes.charCodeAt(335)],
    [0, 160, 255, 250],
  );
});

test('cells that are no week are refused, and a reserved byte is empty', () => {
  assert.equal(decodeWeek(''), null);
  assert.equal(decodeWeek(EMPTY_CELLS.slice(4)), null);
  assert.equal(decodeWeek(`${EMPTY_CELLS}////`), null);
  assert.equal(decodeWeek(EMPTY_CELLS.replace('/', '!')), null);
  const reserved = btoa(String.fromCharCode(251, ...Array.from({ length: CELLS - 1 }, () => 255)));
  assert.deepEqual(decodeWeek(reserved), BLANK);
});

test('a value outside what a cell holds is kept within it', () => {
  const bytes = atob(encodeWeek(painted(painted(BLANK, 0, 0, 1, 2), 0, 1, 2, 31.04)));
  assert.deepEqual([bytes.charCodeAt(0), bytes.charCodeAt(1)], [0, 250]);
});

test('a day’s periods are its stretches at one temperature', () => {
  let week = painted(BLANK, 2, 0, 12, 18);
  week = painted(week, 2, 12, 16, 21.5);
  week = painted(week, 2, 44, 48, 18);
  assert.deepEqual(periods(week, 2), [
    { from: 0, to: 12, value: 18 },
    { from: 12, to: 16, value: 21.5 },
    { from: 44, to: 48, value: 18 },
  ]);
  assert.deepEqual(periods(week, 1), [], 'the day before is its own');
  assert.deepEqual(periods(week, 3), []);
  // A day full of one value, and one that ends where the next begins at the same value.
  assert.deepEqual(periods(painted(BLANK, 6, 0, 48, 20), 6), [{ from: 0, to: 48, value: 20 }]);
  const across = painted(painted(BLANK, 0, 40, 48, 18), 1, 0, 12, 18);
  assert.deepEqual(periods(across, 0), [{ from: 40, to: 48, value: 18 }]);
  assert.deepEqual(periods(across, 1), [{ from: 0, to: 12, value: 18 }]);
});

test('a period keeps its key while it is edited', () => {
  const day = (...all: [from: number, to: number][]) => all.map(([from, to]) => ({ from, to, value: 18 }));
  const keys = (list: readonly { key: number }[]) => list.map(({ key }) => key);
  const first = keyed([], day([0, 12], [20, 24]));
  assert.deepEqual(keys(first), [0, 1]);
  assert.deepEqual(keys(keyed(first, day([0, 10], [18, 24]))), [0, 1], 'an end moved, and a start');
  assert.deepEqual(keys(keyed(first, day([20, 24]))), [1], 'the first removed');
  assert.deepEqual(keys(keyed(first, day([0, 12], [14, 16], [20, 24]))), [0, 2, 1], 'one added between');
  assert.deepEqual(keys(keyed(first, day([0, 5], [6, 12], [20, 24]))), [0, 2, 1], 'one cut in two');
});

test('painting stays within its day', () => {
  const week = painted(BLANK, 3, -5, 99, 19);
  assert.deepEqual(periods(week, 3), [{ from: 0, to: 48, value: 19 }]);
  assert.equal(week.filter((cell) => cell !== null).length, DAY_CELLS);
  assert.ok(sameWeek(painted(week, 3, 0, 48, null), BLANK));
});

test('a period moved leaves its old cells empty and takes its new ones', () => {
  const week = painted(painted(BLANK, 0, 12, 16, 21), 0, 20, 24, 19);
  const [first] = periods(week, 0);
  assert.ok(first);
  // Its end pulled later, over the next period's start; then its temperature alone.
  const longer = moved(week, 0, first, { ...first, to: 22 });
  assert.deepEqual(periods(longer, 0), [
    { from: 12, to: 22, value: 21 },
    { from: 22, to: 24, value: 19 },
  ]);
  const warmer = moved(week, 0, first, { ...first, value: 22.5 });
  assert.deepEqual(periods(warmer, 0)[0], { from: 12, to: 16, value: 22.5 });
  const later = moved(week, 0, first, { from: 14, to: 18, value: 21 });
  assert.deepEqual(periods(later, 0)[0], { from: 14, to: 18, value: 21 });
});

test('a day is copied to others, whole', () => {
  let week = painted(BLANK, 0, 0, 12, 18);
  week = painted(week, 4, 20, 30, 23);
  const copy = copied(week, 0, [1, 4]);
  assert.deepEqual(periods(copy, 1), periods(week, 0));
  assert.deepEqual(periods(copy, 4), periods(week, 0), 'what the day held is gone');
  assert.deepEqual(periods(copy, 2), []);
  assert.deepEqual(periods(copy, 0), periods(week, 0));
});

test('a cell’s time', () => {
  assert.deepEqual([0, 1, 13, 47, 48].map(clockOf), ['00:00', '00:30', '06:30', '23:30', '24:00']);
});

test('a new period goes where the day has room', () => {
  assert.deepEqual(roomFor(BLANK, 0), { from: 0, to: 12 });
  const night = painted(BLANK, 0, 0, 12, 18);
  assert.deepEqual(roomFor(night, 0), { from: 12, to: 16 });
  assert.deepEqual(roomFor(painted(BLANK, 0, 40, 46, 18), 0), { from: 46, to: 48 });
  // Its last period ends the day: the longest empty stretch.
  const evening = painted(painted(BLANK, 0, 2, 4, 18), 0, 44, 48, 18);
  assert.deepEqual(roomFor(evening, 0), { from: 4, to: 8 });
  assert.deepEqual(roomFor(painted(painted(BLANK, 0, 0, 20, 18), 0, 22, 48, 19), 0), { from: 20, to: 22 });
  assert.equal(roomFor(painted(BLANK, 0, 0, 48, 18), 0), null);
});

test('a new period starts at the week’s last temperature, or as a setback', () => {
  assert.equal(newValue(BLANK, 21.5, 5, 30), 19.5);
  assert.equal(newValue(BLANK, 21.3, 5, 30), 19.5);
  assert.equal(newValue(BLANK, 19, 18, 30), 18);
  assert.equal(newValue(painted(BLANK, 2, 0, 4, 17), 21.5, 5, 30), 17);
});

/** An editor with fake time and a root the test answers for. */
class World {
  now = 0;
  /** The root's week, and its number. */
  cells = EMPTY_CELLS;
  reads = 0;
  written: string[] = [];
  /** What the root answers a write with; a test sets `hold` to answer by hand. */
  outcome: Outcome = { kind: 'done' };
  hold: ((outcome: Outcome) => void)[] | null = null;
  /** What the root answers a read with, in place of its week. */
  readOutcome: Outcome | null = null;
  timers: { at: number; f: () => void; live: boolean }[] = [];
  state!: WeekState;
  editor = new WeekEditor({
    read: () => {
      this.reads += 1;
      return this.#answer(this.readOutcome ?? { kind: 'done', cells: this.cells });
    },
    write: (cells) => {
      this.written.push(cells);
      if (this.outcome.kind === 'done') this.cells = cells;
      return this.#answer(this.outcome);
    },
    after: (ms, f) => {
      const timer = { at: this.now + ms, f, live: true };
      this.timers.push(timer);
      return () => {
        timer.live = false;
      };
    },
  });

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

const NIGHT: Week = painted(BLANK, 0, 0, 12, 18);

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
  w.cells = encodeWeek(NIGHT);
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
  w.cells = encodeWeek(NIGHT);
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
  w.editor.edit(painted(NIGHT, 0, 0, 12, null));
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
  assert.deepEqual(w.written, [encodeWeek(NIGHT)]);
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
  const more = painted(NIGHT, 1, 0, 12, 18);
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
  const other = painted(BLANK, 5, 10, 20, 23);
  w.cells = encodeWeek(other);
  w.editor.feed(1, true);
  await w.settle();
  assert.deepEqual([w.state.saved, w.state.draft, w.state.overtaken], [other, NIGHT, true]);
  await w.editor.save();
  assert.deepEqual([w.state.saved, w.state.draft, w.state.overtaken], [NIGHT, null, false]);
  // Changed elsewhere to what the draft is: no draft is left.
  w.editor.edit(other);
  w.cells = encodeWeek(other);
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
  w.cells = encodeWeek(NIGHT);
  w.editor.feed(1, true);
  assert.equal(w.reads, 2);
  w.hold.shift()?.({ kind: 'done' });
  w.hold.shift()?.({ kind: 'done' });
  await w.settle();
  assert.deepEqual(w.state.saved, NIGHT);
});
