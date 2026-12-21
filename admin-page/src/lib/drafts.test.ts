import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import type { DraftState } from './draft.ts';
import { Drafts, arrival, pageName } from './drafts.ts';
import type { Glass } from './messages.ts';
import { type Route, href } from './route.ts';
import type { RoomForm } from './settings.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House } from './tree.ts';

const GLASS: Glass = {
  language: 'polish',
  clock_show: 'time',
  time_format: 'h24',
  date_format: 'iso',
  accent: 'amber',
};

function house(change: Partial<House> = {}): House {
  return {
    ...EMPTY,
    zones: new Map([
      [0, zone({ zone: 0, unit: '1', name: 'Hall' })],
      [1, zone({ zone: 1, unit: '5-2', board: '5', name: 'Study' })],
    ]),
    devices: new Map([
      ['root', device('root', { kind: 'coordinator' })],
      ['1', device('1')],
      ['5', device('5', { kind: 'coordinator' })],
      ['5-2', device('5-2')],
    ]),
    glass: GLASS,
    layout: [],
    ...change,
  };
}

/** The drafts, whose asks and arrivals the test answers. */
function bench() {
  const asked: Command[] = [];
  const answers: ((outcome: Outcome) => void)[] = [];
  const reached: ((there: boolean) => void)[] = [];
  const drafts = new Drafts({
    ask: (command) => {
      asked.push(command);
      return new Promise((resolve) => answers.push(resolve));
    },
    reached: () => new Promise((resolve) => reached.push(resolve)),
    after: () => () => undefined,
  });
  let unsaved: readonly Route[] = [];
  drafts.subscribe((pages) => (unsaved = pages));
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  return { drafts, asked, answers, reached, unsaved: () => unsaved.map(href), settle };
}

/** What `draft` shows now. */
function stateOf<T>(draft: { subscribe(run: (state: DraftState<T>) => void): () => void }): DraftState<T> {
  let state: DraftState<T> | null = null;
  draft.subscribe((now) => (state = now))();
  assert.ok(state);
  return state;
}

const HALL: Route = { view: 'room', zone: 0 };

test('a draft left unsaved is there when its page is opened again, and its page is named', () => {
  const { drafts, unsaved } = bench();
  drafts.feed(house(), true);
  drafts.room(0).edit({ name: 'Porch' });
  drafts.week(0);
  assert.deepEqual(unsaved(), ['#/rooms/1']);
  drafts.leave(HALL);
  assert.equal(stateOf<RoomForm>(drafts.room(0)).shown?.name, 'Porch');
  drafts.room(0).discard();
  assert.deepEqual(unsaved(), []);
  assert.equal(pageName(house(), HALL), 'Hall');
});

test('one left as it was is forgotten, and made anew from what the house holds', () => {
  const { drafts } = bench();
  drafts.feed(house(), true);
  const first = drafts.room(0);
  assert.equal(drafts.room(0), first);
  drafts.leave({ view: 'room', zone: 1 });
  assert.equal(drafts.room(0), first, 'another page was left');
  drafts.leave(HALL);
  assert.notEqual(drafts.room(0), first);
});

test('a draft learns of a change made elsewhere while its page is not shown', () => {
  const { drafts } = bench();
  drafts.feed(house(), true);
  drafts.room(0).edit({ name: 'Porch' });
  drafts.leave(HALL);
  const zones = new Map([[0, zone({ zone: 0, name: 'Entrance' })]]);
  drafts.feed(house({ zones }), true);
  const { shown, overtaken } = stateOf<RoomForm>(drafts.room(0));
  assert.deepEqual([shown?.name, overtaken], ['Porch', true]);
});

test('what was saved is not taken back by a message of something else, before the root tells it', async () => {
  const b = bench();
  const before = house();
  b.drafts.feed(before, true);
  const draft = b.drafts.glass();
  draft.edit({ language: 'english' });
  const saving = draft.save();
  b.answers[0]?.({ kind: 'done' });
  await saving;
  // Another room's temperature: the house still holds the old language.
  b.drafts.feed({ ...before, marks: new Map() }, true);
  assert.equal(stateOf<Glass>(draft).shown?.language, 'english');
  assert.deepEqual(stateOf<Glass>(draft).said, { kind: 'way' });
  b.reached[0]?.(true);
  await b.settle();
  assert.deepEqual(stateOf<Glass>(draft).said, { kind: 'there' });
});

test('a unit that answers again takes back that it does not', async () => {
  const b = bench();
  const silent = house({ devices: new Map([...house().devices, ['1', device('1', { stale: true })]]) });
  b.drafts.feed(silent, true);
  const draft = b.drafts.room(0);
  draft.edit({ name: 'Porch' });
  const saving = draft.save();
  b.answers[0]?.({ kind: 'done' });
  await saving;
  b.reached[0]?.(true);
  await b.settle();
  assert.equal(stateOf<RoomForm>(draft).said?.kind, 'waits');
  b.drafts.feed({ ...silent }, true);
  await b.settle();
  assert.equal(b.reached.length, 1, 'still silent');
  b.drafts.feed(house(), true);
  await b.settle();
  assert.equal(stateOf<RoomForm>(draft).said?.kind, 'waits', 'back, but it has not got it yet');
  b.reached[1]?.(true);
  await b.settle();
  assert.deepEqual(stateOf<RoomForm>(draft).said, { kind: 'there' });
});

test('a room gone takes its draft with it, once the feed told the whole house', () => {
  const { drafts, unsaved } = bench();
  drafts.feed(house(), true);
  drafts.room(0).edit({ name: 'Porch' });
  const zones = new Map([[1, zone({ zone: 1 })]]);
  drafts.feed(house({ zones, confirming: { zones: new Set(), devices: new Set(), clocks: 0 } }), true);
  assert.deepEqual(unsaved(), ['#/rooms/1'], 'not told yet');
  drafts.feed(house({ zones }), true);
  assert.deepEqual(unsaved(), []);
});

test('logged out, nothing is kept', () => {
  const { drafts, unsaved } = bench();
  drafts.feed(house(), true);
  drafts.room(0).edit({ name: 'Porch' });
  drafts.glass().edit({ language: 'english' });
  assert.deepEqual(unsaved(), ['#/rooms/1', '#/settings']);
  drafts.clear();
  assert.deepEqual(unsaved(), []);
});

test('a week that could not be read is not asked for again at every message', async () => {
  const b = bench();
  b.drafts.feed(house(), true);
  b.drafts.week(0);
  b.answers[0]?.({ kind: 'lost' });
  await b.settle();
  b.drafts.feed(house(), true);
  assert.equal(b.asked.length, 1);
});

test('what was set waits for the devices it is for, and says which does not answer', () => {
  const stale = (path: string, kind: 'room_unit' | 'coordinator' = 'room_unit') =>
    house({ devices: new Map([...house().devices, [path, device(path, { kind, stale: true })]]) });
  assert.deepEqual(arrival(house(), 1, true), { kind: 'there' });
  assert.equal(arrival(house(), 1, false).kind, 'waits');
  const why = (of: House, zone: number | null) => {
    const a = arrival(of, zone, true);
    return a.kind === 'waits' ? a.why : null;
  };
  assert.match(why(stale('5-2'), 1) ?? '', /The room unit does not answer/);
  assert.match(why(stale('5-2'), null) ?? '', /Study’s room unit/);
  assert.equal(why(stale('5-2'), 0), null, 'another room’s');
  const never = house({ devices: new Map([...house().devices].filter(([path]) => path !== '1')) });
  assert.match(why(never, null) ?? '', /Hall’s room unit/, 'one that never answered');
  assert.match(why(stale('5', 'coordinator'), 1) ?? '', /Coordinator does not answer/);
});
