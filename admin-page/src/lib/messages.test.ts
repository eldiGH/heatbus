import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parse, showVersion } from './messages.ts';
import { retryAfter } from './api.ts';

// As `heatbus_node::admin::feed`'s tests write them.
test('the root’s hello and clock', () => {
  assert.deepEqual(parse('{"type":"hello","firmware":[0,107],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}'), {
    type: 'hello',
    firmware: [0, 107],
    protocol: [1, 1],
    login: Date.parse('2027-01-15T08:00:00Z'),
  });
  assert.deepEqual(parse('{"type":"clock","utc":null}'), { type: 'clock', utc: null });
  assert.deepEqual(parse('{"type":"clock","utc":"2000-01-01T00:00:00Z"}'), { type: 'clock', utc: 946_684_800_000 });
});

test('a type it does not know is kept by name', () => {
  assert.deepEqual(parse('{"type":"rollout","stage":1}'), { type: 'unknown', name: 'rollout' });
});

test('what the root never sends is refused', () => {
  for (const text of [
    '',
    'null',
    '[]',
    '{}',
    '{"type":7}',
    '{"type":"clock"}',
    '{"type":"clock","utc":"yesterday"}',
    '{"type":"hello","firmware":[0],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}',
    '{"type":"hello","firmware":[0,1.5],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}',
    '{"type":"hello","firmware":[0,1],"protocol":[1,1]}',
  ]) {
    assert.equal(parse(text), null, text);
  }
});

test('versions as the tools show them', () => {
  assert.equal(showVersion([0, 111]), '0.111');
});

test('Retry-After in seconds, at least one', () => {
  assert.equal(retryAfter('30'), 30);
  assert.equal(retryAfter(null), 1);
  assert.equal(retryAfter('0'), 1);
  assert.equal(retryAfter('soon'), 1);
});
