import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import {
  GROUPS,
  type Layout,
  LayoutEditor,
  type LayoutState,
  SAID_MS,
  decodeLayout,
  encodeLayout,
  groupMoved,
  nameError,
  only,
  renamed,
  sound,
  withGroup,
  withoutGroup,
  zoneMoved,
  zonePut,
} from './layout.ts';
import { parse } from './messages.ts';

const HOUSE: Layout = [
  { name: 'Ground floor', zones: [2, 0] },
  { name: 'Piętro', zones: [5] },
];

test('a layout is written as the root holds it and read back', () => {
  const text = encodeLayout(HOUSE);
  assert.equal(text.length, 384, '`feed::LAYOUT_CHARS`');
  const bytes = atob(text);
  assert.equal(bytes.slice(0, 13), 'Ground floor\0');
  const place = (zone: number) => [bytes.charCodeAt(192 + 2 * zone), bytes.charCodeAt(193 + 2 * zone)];
  assert.deepEqual(
    [place(0), place(1), place(2), place(5)],
    [
      [1, 1],
      [0, 0],
      [1, 0],
      [2, 0],
    ],
  );
  assert.deepEqual(decodeLayout(text), HOUSE);
  assert.deepEqual(decodeLayout(encodeLayout([])), []);
  assert.deepEqual(decodeLayout(encodeLayout([{ name: ' Up ', zones: [] }])), [{ name: 'Up', zones: [] }]);
  for (const bad of ['', '!', text.slice(4), `${text}AAAA`]) assert.equal(decodeLayout(bad), null);
  assert.deepEqual(parse(JSON.stringify({ type: 'layout', layout: text })), { type: 'layout', layout: HOUSE });
  assert.equal(parse('{"type":"layout","layout":"AAAA"}'), null);
});

test('a name fits by its bytes', () => {
  assert.equal(nameError('Łazienka na piętrze'), null);
  assert.equal(nameError(` ${'x'.repeat(24)} `), null);
  assert.match(nameError('x'.repeat(25)) ?? '', /Too long/);
  assert.match(nameError('ł'.repeat(13)) ?? '', /Too long/);
  assert.match(nameError('  ') ?? '', /needs a name/);
  assert.match(nameError('a\tb') ?? '', /plain text/);
  assert.ok(sound(HOUSE) && !sound(withGroup(HOUSE)));
});

test('groups and rooms move, and a group removed leaves its rooms in none', () => {
  const zones = (layout: Layout) => layout.map((group) => group.zones);
  assert.deepEqual(zones(zoneMoved(HOUSE, 0, -1)), [[0, 2], [5]]);
  assert.deepEqual(zoneMoved(HOUSE, 0, 1), HOUSE, 'the last stays last');
  assert.deepEqual(zones(zonePut(HOUSE, 2, 1)), [[0], [5, 2]]);
  assert.deepEqual(zones(zonePut(HOUSE, 2, null)), [[0], [5]]);
  assert.deepEqual(zones(zonePut(HOUSE, 9, 0)), [[2, 0, 9], [5]]);
  assert.deepEqual(groupMoved(HOUSE, 1, -1), [HOUSE[1], HOUSE[0]]);
  assert.deepEqual(groupMoved(HOUSE, 0, -1), HOUSE);
  assert.deepEqual(withoutGroup(HOUSE, 0), [HOUSE[1]]);
  assert.equal(renamed(HOUSE, 1, 'Up')[1]?.name, 'Up');
  assert.deepEqual(zones(only(HOUSE, new Set([0, 5]))), [[0], [5]]);
  let full: Layout = [];
  for (let i = 0; i < GROUPS + 2; i += 1) full = withGroup(full);
  assert.equal(full.length, GROUPS);
});

/** An editor, what it sent, and how the next save ends. */
function bench() {
  const sent: string[] = [];
  const timers: { ms: number; f: () => void }[] = [];
  let answer: (outcome: Outcome) => void = () => undefined;
  const editor = new LayoutEditor({
    write: (layout) => {
      sent.push(layout);
      return new Promise((resolve) => (answer = resolve));
    },
    after: (ms, f) => {
      const timer = { ms, f };
      timers.push(timer);
      return () => timers.splice(timers.indexOf(timer), 1);
    },
  });
  let state!: LayoutState;
  editor.subscribe((s) => (state = s));
  return {
    editor,
    sent,
    timers,
    state: () => state,
    answer: async (outcome: Outcome) => {
      answer(outcome);
      await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test('a draft is sent whole, and shown as saved whether the feed or the result comes first', async () => {
  for (const feedFirst of [true, false]) {
    const b = bench();
    b.editor.edit(HOUSE);
    assert.equal(b.state().draft, null, 'nothing to edit before the feed told');
    b.editor.feed([]);
    b.editor.edit([{ name: 'Up ', zones: [1] }]);
    const wanted = [{ name: 'Up', zones: [1] }];
    void b.editor.save();
    void b.editor.save();
    assert.deepEqual(b.sent, [encodeLayout(wanted)], 'once');
    if (feedFirst) b.editor.feed(wanted);
    assert.equal(b.state().overtaken, false, 'its own change');
    await b.answer({ kind: 'done' });
    if (!feedFirst) b.editor.feed(wanted);
    assert.deepEqual(b.state(), {
      saved: wanted,
      draft: null,
      saving: false,
      error: null,
      justSaved: true,
      overtaken: false,
    });
    assert.equal(b.timers[0]?.ms, SAID_MS);
    b.timers[0].f();
    assert.equal(b.state().justSaved, false);
  }
});

test('a space typed at a name’s end stays in the draft', () => {
  const b = bench();
  b.editor.feed(HOUSE);
  b.editor.edit(renamed(HOUSE, 1, 'Piętro '));
  assert.equal(b.state().draft?.[1]?.name, 'Piętro ');
  b.editor.edit(renamed(HOUSE, 1, 'Piętro'));
  assert.equal(b.state().draft, null, 'back as it was');
});

test('a change from elsewhere is told beside the draft, and a discard shows it', () => {
  const b = bench();
  b.editor.feed(HOUSE);
  b.editor.edit(withoutGroup(HOUSE, 0));
  const theirs = renamed(HOUSE, 0, 'Down');
  b.editor.feed(theirs);
  assert.deepEqual([b.state().saved, b.state().overtaken], [theirs, true]);
  b.editor.discard();
  assert.deepEqual([b.state().draft, b.state().overtaken], [null, false]);
});

test('a save refused or lost keeps the draft, and a group without a name is not sent', async () => {
  const b = bench();
  b.editor.feed([]);
  b.editor.edit(withGroup([]));
  await b.editor.save();
  assert.equal(b.sent.length, 0);
  b.editor.edit(HOUSE);
  void b.editor.save();
  await b.answer({ kind: 'lost' });
  assert.deepEqual([b.state().draft, b.state().saving], [HOUSE, false]);
  assert.match(b.state().error ?? '', /No answer/);
  void b.editor.save();
  assert.equal(b.state().error, null);
  b.editor.edit(renamed(HOUSE, 0, 'Down'));
  await b.answer({ kind: 'done' });
  assert.equal(b.state().draft?.[0]?.name, 'Down', 'edited while it was sent');
});
