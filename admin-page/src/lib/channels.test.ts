import assert from 'node:assert/strict';
import { test } from 'node:test';

import { channelWords, openWords } from './channels.ts';
import type { Channel } from './messages.ts';
import { zone } from './testing.ts';

const channel = (change: Partial<Channel> = {}): Channel => ({
  zone: 0,
  nc: false,
  valve: 'open',
  feed: 'off',
  ...change,
});

test('an open channel says what its room heats to, a closed one that it is warm enough', () => {
  const heats = channelWords(channel(), zone({ target: 21.5, setpoint: 21.5 }));
  assert.deepEqual(heats, {
    flow: 'open',
    valve: 'Open',
    why: 'Its room heats to 21.5°',
    feed: 'Normally open, not fed',
  });
  const warm = channelWords(channel({ valve: 'closed', feed: 'on' }), zone({ current: 21.7, target: 21.5 }));
  assert.equal(warm.why, 'Its room is warm enough: 21.7°, to 21.5°');
  assert.equal(warm.feed, 'Normally open, fed');
  const guarded = channelWords(channel(), zone({ target: 19, setpoint: 18 }));
  assert.equal(guarded.why, 'Its room heats to 19.0°, the condensation guard’s floor');
  const minimum = channelWords(channel(), zone({ current: 21.6, target: 16, openMinutes: 6 }));
  assert.equal(minimum.why, 'Warm enough: stays open 6 min more, as a loop opens for at least 15');
});

test('the failsafe, the minimum length and a zone nobody regulates are each said', () => {
  assert.equal(
    channelWords(channel(), zone({ regulation: 'lost', duty: 0.3 })).why,
    'No temperature to go by: heating blind, on 30 % of the time',
  );
  assert.equal(channelWords(channel({ valve: 'closed' }), zone({ regulation: 'lost' })).flow, 'closed');
  assert.equal(
    channelWords(channel(), zone({ regulation: 'boot' })).why,
    'Just started: heating until the first readings come',
  );
  assert.equal(channelWords(channel({ valve: 'closed' }), zone({ regulation: 'boot' })).why, null);
  const kept = channelWords(channel({ valve: 'kept_open', nc: true, feed: 'waiting' }), zone());
  assert.deepEqual(kept, {
    flow: 'kept',
    valve: 'Held open',
    why: 'The minimum open pipe length holds it open',
    feed: 'Normally closed, waiting its turn to be fed',
  });
  const nobody = 'Nothing regulates its room: open, as a failsafe';
  assert.equal(channelWords(channel(), zone({ regulation: null })).why, nobody);
  assert.equal(channelWords(channel({ zone: 30 }), undefined).why, nobody, 'a zone the feed tells nothing of');
  assert.equal(channelWords(channel({ valve: 'closed' }), zone({ regulation: null })).why, null);
});

test('a channel in no zone is not in use, and not counted', () => {
  const unused = channel({ zone: null, valve: 'closed' });
  assert.deepEqual(channelWords(unused, undefined), {
    flow: 'unused',
    valve: 'Not in use',
    why: null,
    feed: 'Never fed',
  });
  assert.equal(openWords([unused]), null);
  assert.equal(
    openWords([channel(), channel({ valve: 'kept_open' }), channel({ valve: 'closed' }), unused]),
    '2 of 3 open',
  );
});
