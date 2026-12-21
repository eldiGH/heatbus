import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { MOVE_MS, Pace, shifts } from './motion.ts';

/** How long a bar takes to each of `figures`, a value and when it came, to the ms. */
function paced(...figures: [value: number, at: number][]): number[] {
  const pace = new Pace();
  return figures.map(([value, at]) => Math.round(pace.next(value, at)));
}

test('the stylesheet moves for as long as the script', () => {
  const css = readFileSync(new URL('../app.css', import.meta.url), 'utf8');
  assert.match(css, new RegExp(`--move: ${MOVE_MS}ms;`));
});

test('a bar takes a little longer to a figure than the next takes to come', () => {
  assert.deepEqual(paced([10, 5000], [11, 6000], [12, 7000]), [0, 1150, 1150]);
  assert.deepEqual(paced([10, 0], [30, 4000], [50, 8000]), [0, 4600, 4600]);
});

test('its pace follows figures that come faster or slower', () => {
  assert.deepEqual(paced([10, 0], [20, 1000], [30, 3000], [40, 5100]), [0, 1150, 1725, 2070]);
});

test('a long silence does not slow the bar for as long', () => {
  assert.deepEqual(paced([10, 0], [20, 120_000]), [0, 11_500]);
});

test('the end is reached at once, and a bar that begins again goes back at once', () => {
  assert.deepEqual(paced([90, 0], [100, 9000]), [0, MOVE_MS]);
  assert.deepEqual(paced([50, 0], [60, 9000], [0, 18_000], [1, 18_500]), [0, 10_350, MOVE_MS, 575]);
});

test('rows that changed places are told how far they moved, and no others', () => {
  const height = (key: string) => ({ a: 40, b: 60, c: 50, x: 45 })[key] ?? 0;
  const of = (before: string, now: string) => [...shifts(before.split(' '), now.split(' '), height)];
  assert.deepEqual(of('x', 'a b c'), [], 'all new');
  assert.deepEqual(of('a c', 'a b c'), [], 'one grows in between');
  assert.deepEqual(of('a b c', 'c'), [], 'two gone');
  assert.deepEqual(of('a b c', 'x b a c'), [
    ['b', 40],
    ['a', -60],
  ]);
});
