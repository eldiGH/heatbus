import assert from 'node:assert/strict';
import { test } from 'node:test';

import { countdown, drift, rootNow, span } from './time.ts';

test('the root’s clock moves on between its messages', () => {
  assert.equal(rootNow({ utc: 10_000, at: 500 }, 1250), 10_750);
  assert.equal(rootNow({ utc: 10_000, at: 500 }, 400), 10_000, 'never back');
  assert.equal(rootNow({ utc: null, at: 500 }, 1250), null);
  assert.equal(rootNow(null, 1250), null);
});

test('a drift is shown only past the feed’s own delay', () => {
  assert.equal(drift({ utc: 1_000_500, at: 1_000_000 }), null);
  assert.equal(drift({ utc: 1_005_000, at: 1_000_000 }), '5 s ahead of this computer');
  assert.equal(drift({ utc: 1_000_000, at: 1_180_000 }), '3 min behind this computer');
  assert.equal(drift({ utc: null, at: 0 }), null);
});

test('spans, roughly', () => {
  assert.equal(span(4_000), '4 s');
  assert.equal(span(59_000), '59 s');
  assert.equal(span(90_000), '2 min');
  assert.equal(span(3 * 3_600_000), '3 h');
  assert.equal(span(5 * 86_400_000), '5 days');
});

test('a wait counted down', () => {
  assert.equal(countdown(45), '45 s');
  assert.equal(countdown(65), '1:05');
  assert.equal(countdown(900), '15:00');
});
