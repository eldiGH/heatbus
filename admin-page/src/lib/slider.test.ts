import assert from 'node:assert/strict';
import { test } from 'node:test';

import { fractionOf, keyed, valueAt } from './slider.ts';

test('a value lies along the track by its place between the limits', () => {
  assert.equal(fractionOf(5, 5, 30), 0);
  assert.equal(fractionOf(17.5, 5, 30), 0.5);
  assert.equal(fractionOf(40, 5, 30), 1);
  assert.equal(fractionOf(3, 5, 30), 0);
  assert.equal(fractionOf(20, 20, 20), 0);
});

test('a place on the track is the nearest half degree, within the limits', () => {
  assert.equal(valueAt(0, 5, 30, 0.5), 5);
  assert.equal(valueAt(1, 5, 30, 0.5), 30);
  assert.equal(valueAt(0.5, 5, 30, 0.5), 17.5);
  assert.equal(valueAt(0.629, 5, 30, 0.5), 20.5);
  assert.equal(valueAt(-1, 5, 30, 0.5), 5);
  assert.equal(valueAt(2, 5, 30, 0.5), 30);
  // Limits off the half degrees are still the ends.
  assert.equal(valueAt(0, 16.3, 24.2, 0.5), 16.3);
  assert.equal(valueAt(1, 16.3, 24.2, 0.5), 24.2);
  assert.equal(valueAt(0.1, 16.3, 24.2, 0.5), 17);
});

test('the keys move it as a slider’s do', () => {
  assert.equal(keyed('ArrowRight', 21, 5, 30, 0.5), 21.5);
  assert.equal(keyed('ArrowDown', 21.3, 5, 30, 0.5), 21);
  assert.equal(keyed('PageUp', 21, 5, 30, 0.5), 23);
  assert.equal(keyed('PageDown', 6, 5, 30, 0.5), 5);
  assert.equal(keyed('Home', 21, 5, 30, 0.5), 5);
  assert.equal(keyed('End', 21, 5, 30, 0.5), 30);
  assert.equal(keyed('a', 21, 5, 30, 0.5), null);
});
