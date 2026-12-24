import assert from 'node:assert/strict';
import { test } from 'node:test';

import { AWAY_MS, Away } from './away.ts';

/** A page whose time the test lets pass, with what was done to its feed. */
function page() {
  const done: string[] = [];
  const world = { needed: false, timers: new Set<() => void>() };
  const away = new Away({
    needed: () => world.needed,
    close: () => done.push('close'),
    open: () => done.push('open'),
    after: (ms, f) => {
      assert.equal(ms, AWAY_MS);
      world.timers.add(f);
      return () => world.timers.delete(f);
    },
  });
  const minute = () => {
    const due = [...world.timers];
    world.timers.clear();
    for (const f of due) f();
  };
  return { away, world, done, minute };
}

test('a page hidden for a minute closes its feed, once, and opens it when shown', () => {
  const { away, done, minute } = page();
  away.hidden();
  away.hidden();
  minute();
  away.hidden();
  minute();
  assert.deepEqual(done, ['close']);
  assert.equal(away.shown(), true);
  assert.equal(away.shown(), false);
  assert.deepEqual(done, ['close', 'open']);
});

test('a page looked at again within the minute keeps its feed', () => {
  const { away, done, minute } = page();
  away.hidden();
  assert.equal(away.shown(), false);
  minute();
  assert.deepEqual(done, []);
});

test('an upload under way keeps the feed until it is done', () => {
  const { away, world, done, minute } = page();
  world.needed = true;
  away.hidden();
  minute();
  minute();
  assert.deepEqual(done, []);
  world.needed = false;
  minute();
  assert.deepEqual(done, ['close']);
});
