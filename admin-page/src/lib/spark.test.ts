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
  assert.deepEqual(s, { line: 'M0,9H50V1H100', area: 'M0,9H50V1H100V10H0Z', target: null });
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
