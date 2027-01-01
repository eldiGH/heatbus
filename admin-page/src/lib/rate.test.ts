import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Transfer, paceWords, speed, told } from './rate.ts';

/** A transfer of `of` after `figures`, each what had come and when, ms. */
function transfer(of: number, ...figures: [done: number, at: number][]): Transfer {
  const first = told(undefined, figures[0]?.[0] ?? 0, of, figures[0]?.[1] ?? 0);
  return figures.slice(1).reduce((t, [done, at]) => told(t, done, of, at), first);
}

test('a speed is told once two seconds of it were seen, in bytes only where they are known', () => {
  const start: [number, number][] = [
    [0, 0],
    [48_000, 1000],
  ];
  assert.equal(paceWords(transfer(1_700_000, ...start), true, 1000), null);
  const going = transfer(1_700_000, ...start, [144_000, 3000]);
  assert.equal(paceWords(going, true, 3000), '48 KB/s, about 35 s left');
  assert.equal(paceWords(transfer(100, [10, 0], [20, 2000], [30, 4000]), false, 4000), 'about 15 s left');
});

test('the time left runs on between two figures, and ends at a few seconds', () => {
  const t = transfer(100, [0, 0], [50, 10_000]);
  assert.deepEqual(
    [10_000, 13_000, 19_000, 24_000].map((now) => paceWords(t, false, now)),
    ['about 10 s left', 'about 10 s left', 'a few seconds left', 'a few seconds left'],
  );
});

test('a slow line says how long it will really take', () => {
  // 9600 baud, where 1 Mbaud failed.
  const slow = transfer(1_700_000, [0, 0], [4000, 5000]);
  assert.equal(paceWords(slow, true, 5000), '0.8 KB/s, about 36 min left');
  assert.equal(paceWords(transfer(1_700_000, [0, 0], [1000, 5000]), true, 5000), '0.2 KB/s, about 2 h left');
});

test('a per cent that takes longer than the silence allowed keeps its time left until the next', () => {
  // A coordinator's image at 9600 baud, told in per cent.
  const t = transfer(100, [10, 0], [11, 22_000], [12, 44_000]);
  assert.deepEqual(
    [44_000, 62_000, 66_000].map((now) => paceWords(t, false, now)),
    ['about 33 min left', 'about 32 min left', 'about 32 min left'],
  );
  assert.equal(speed(t, 88_001), null, 'twice as long as the last one took');
});

test('the speed is the last ten seconds’, whatever came before', () => {
  const t = transfer(1000, [0, 0], [10, 20_000], [20, 22_000], [420, 30_000], [520, 32_000]);
  assert.equal(speed(t, 32_000)?.perSecond, 510 / 12);
});

test('a transfer that stands still, or begins again, has no speed', () => {
  const t = transfer(100, [0, 0], [50, 10_000]);
  assert.equal(told(t, 50, 100, 12_000), t, 'told again for another port’s sake');
  assert.equal(speed(t, 30_001), null);
  assert.deepEqual(told(t, 3, 100, 11_000).figures, [{ at: 11_000, done: 3 }]);
  assert.deepEqual(told(t, 60, 200, 11_000).figures, [{ at: 11_000, done: 60 }], 'another image');
});
