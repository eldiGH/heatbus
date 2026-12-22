import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import { Draft, type DraftState } from './draft.ts';
import { SAID_MS } from './said.ts';

interface Form {
  name: string;
  min: number;
  max: number;
}
const FORM: Form = { name: 'Hall', min: 5, max: 30 };

/** A draft, what it sent, its answers and its timers. */
function bench() {
  const sent: Partial<Form>[] = [];
  const answers: ((outcome: Outcome) => void)[] = [];
  const timers: { ms: number; f: () => void }[] = [];
  const draft = new Draft<Form>({
    write: (change) => {
      sent.push(change);
      return new Promise((resolve) => answers.push(resolve));
    },
    taken: (form) => ({ ...form, name: form.name.trim() }),
    after: (ms, f) => {
      const timer = { ms, f };
      timers.push(timer);
      return () => void timers.splice(timers.indexOf(timer), 1);
    },
  });
  let state: DraftState<Form> | null = null;
  draft.subscribe((s) => (state = s));
  return {
    draft,
    sent,
    timers,
    state: () => {
      assert.ok(state);
      return state;
    },
    answer: async (outcome: Outcome) => {
      answers.shift()?.(outcome);
      await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test('only the fields changed are sent, and what was saved is shown until the feed tells it', async () => {
  const b = bench();
  b.draft.edit({ min: 10 });
  assert.equal(b.state().shown, null, 'nothing told yet');
  b.draft.feed(FORM);
  b.draft.edit({ min: 16 });
  b.draft.edit({ name: 'Hall 2 ' });
  assert.deepEqual([b.state().shown, b.state().changed], [{ name: 'Hall 2 ', min: 16, max: 30 }, true]);
  void b.draft.save();
  assert.equal(b.state().saving, true);
  void b.draft.save();
  assert.deepEqual(b.sent, [{ name: 'Hall 2', min: 16 }], 'once');
  await b.answer({ kind: 'done' });
  const { shown, changed, saving, said } = b.state();
  assert.deepEqual(
    [shown, changed, saving, said],
    [{ name: 'Hall 2', min: 16, max: 30 }, false, false, { kind: 'there' }],
  );
  b.draft.feed({ name: 'Hall 2', min: 16, max: 30 });
  assert.deepEqual(b.state().said, { kind: 'there' });
  assert.equal(b.timers[0]?.ms, SAID_MS);
  b.timers[0].f();
  assert.equal(b.state().said, null);
});

test('a field put back is no change, nor is a space at a name’s end', async () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ max: 25 });
  b.draft.edit({ max: 30 });
  assert.equal(b.state().changed, false);
  b.draft.edit({ name: 'Hall ' });
  assert.equal(b.state().shown?.name, 'Hall ', 'typed on');
  await b.draft.save();
  assert.deepEqual([b.sent, b.state().shown, b.state().changed], [[], FORM, false]);
});

test('a change elsewhere joins the form, and is said only where it is of a field changed here', () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ min: 16 });
  b.draft.feed({ ...FORM, max: 24 });
  assert.deepEqual([b.state().shown, b.state().overtaken], [{ ...FORM, min: 16, max: 24 }, false]);
  b.draft.feed({ ...FORM, min: 12, max: 24 });
  assert.deepEqual([b.state().shown?.min, b.state().overtaken], [16, true]);
  b.draft.discard();
  assert.deepEqual([b.state().shown?.min, b.state().changed, b.state().overtaken], [12, false, false]);
});

test('the feed telling what is being saved is no change elsewhere', async () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ min: 16 });
  void b.draft.save();
  b.draft.edit({ min: 17 });
  b.draft.feed({ ...FORM, min: 16 });
  assert.equal(b.state().overtaken, false);
  await b.answer({ kind: 'done' });
  assert.deepEqual([b.state().shown?.min, b.state().changed], [17, true], 'changed while it was sent');
});

test('a field put back while it was sent is a change again', async () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ min: 16 });
  void b.draft.save();
  b.draft.edit({ min: 5 });
  await b.answer({ kind: 'done' });
  assert.deepEqual([b.state().shown?.min, b.state().changed], [5, true]);
});

test('a save refused or lost keeps the changes and says why until the next', async () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ min: 16 });
  void b.draft.save();
  await b.answer({ kind: 'lost' });
  assert.deepEqual([b.state().shown?.min, b.state().changed, b.state().saving], [16, true, false]);
  assert.match(b.state().error ?? '', /No answer/);
  b.draft.edit({ min: 17 });
  assert.equal(b.state().error, null);
});

test('a field told of later is there to be changed, and one no longer told is gone with its change', () => {
  const draft = new Draft<Record<string, string>>({
    write: () => Promise.resolve({ kind: 'done' }),
    taken: (form) => form,
    after: () => () => undefined,
  });
  let state: DraftState<Record<string, string>> | null = null;
  const now = () => {
    draft.subscribe((s) => (state = s))();
    assert.ok(state);
    return state;
  };
  draft.feed({ hall: '80' });
  draft.edit({ hall: '90' });
  draft.feed({ hall: '80', attic: '' });
  assert.deepEqual([now().shown, now().overtaken], [{ hall: '90', attic: '' }, false]);
  draft.edit({ attic: '60' });
  assert.equal(now().shown?.attic, '60');
  draft.feed({ hall: '80' });
  assert.deepEqual(now().shown, { hall: '90' });
});

test('what a failed save sent and the root took all the same is not called changed elsewhere', async () => {
  const b = bench();
  b.draft.feed(FORM);
  b.draft.edit({ name: 'Porch ', min: 10 });
  void b.draft.save();
  await b.answer({ kind: 'lost' });
  b.draft.feed({ ...FORM, name: 'Porch' });
  assert.deepEqual([b.state().overtaken, b.state().changed], [false, true]);
  void b.draft.save();
  assert.deepEqual(b.sent.at(-1), { min: 10 });
});
