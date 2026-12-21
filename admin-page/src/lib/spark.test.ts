import assert from 'node:assert/strict';
import { test } from 'node:test';

import { spark } from './spark.ts';

test('steps from sample to sample, held until now', () => {
  const s = spark(
    [
      { at: 0, value: 20 },
      { at: 50, value: 21 },
    ],
    100,
    100,
    100,
    10,
    null,
  );
  // 20 to 21 with 0.12 of the span above and below, in a box 10 high: 20 at 9.0 from the top, 21 at 1.0.
  assert.deepEqual([s?.line, s?.area, s?.target], ['M0,9H50V1H100', 'M0,9H50V1H100V10H0Z', null]);
});

test('a sample before the window holds at its start, and the target is in the span', () => {
  const s = spark([{ at: -500, value: 20 }], 100, 100, 100, 10, 22);
  assert.equal(s?.line, 'M0,9H100');
  assert.equal(s.target, 1);
});

test('a steady room spans a degree, centred', () => {
  assert.equal(spark([{ at: 0, value: 20 }], 100, 100, 100, 10, null)?.line, 'M0,5H100');
});

test('nothing to draw', () => {
  assert.equal(spark([], 100, 100, 100, 10, 21), null);
  assert.equal(spark([{ at: 200, value: 20 }], 100, 100, 100, 10, null), null);
});

test('a graph just opened spans from its first sample, a minute at least', () => {
  const samples = [
    { at: 100_000, value: 20 },
    { at: 160_000, value: 21 },
  ];
  // Two minutes of samples in a half-hour window: drawn across the whole box.
  assert.equal(spark(samples, 220_000, 1_800_000, 100, 10, null)?.line, 'M0,9H50V1H100');
  // Ten seconds of one: a minute, the sample's start at five sixths.
  assert.equal(spark([{ at: 50_000, value: 20 }], 60_000, 1_800_000, 120, 10, null)?.line, 'M100,5H120');
});

test('round temperatures are marked, a few of them, whatever the span', () => {
  const ticks = (low: number, high: number) =>
    spark(
      [
        { at: 0, value: low },
        { at: 50, value: high },
      ],
      100,
      100,
      100,
      10,
      null,
    )?.ticks;
  assert.deepEqual(ticks(20, 21), [
    { value: 20, y: 9 },
    { value: 20.5, y: 5 },
    { value: 21, y: 1 },
  ]);
  const values = (low: number, high: number) => ticks(low, high)?.map(({ value }) => value);
  assert.deepEqual(values(20.6, 20.6), [20, 20.5, 21], 'a steady room');
  assert.deepEqual(values(16, 21.5), [16, 18, 20, 22]);
  assert.deepEqual(values(5, 30), [10, 20, 30]);
});

test('a point of the graph is read as the temperature held then', () => {
  const s = spark(
    [
      { at: 40_000, value: 20 },
      { at: 70_000, value: 21 },
    ],
    100_000,
    100_000,
    100,
    10,
    null,
  );
  assert.deepEqual(s?.read(0), { at: 40_000, value: 20, y: 9 });
  assert.deepEqual(s.read(0.49), { at: 69_400, value: 20, y: 9 });
  assert.deepEqual(s.read(0.5), { at: 70_000, value: 21, y: 1 });
  assert.deepEqual(s.read(1.2), { at: 100_000, value: 21, y: 1 }, 'past the edge, its end');
  const opened = spark([{ at: 50_000, value: 20 }], 60_000, 1_800_000, 120, 10, null);
  assert.equal(opened?.read(0.5), null, 'before the first');
});
