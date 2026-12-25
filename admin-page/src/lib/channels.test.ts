import assert from 'node:assert/strict';
import { test } from 'node:test';

import { byHandWords, channelWords as wordsAt, openWords, waitingWords } from './channels.ts';
import { whenWords } from './format.ts';
import type { Channel, Zone } from './messages.ts';
import { zone } from './testing.ts';
import { clock } from './time.ts';

const channel = (change: Partial<Channel> = {}): Channel => ({
  zone: 0,
  nc: false,
  valve: 'open',
  feed: 'off',
  turn: null,
  test: null,
  ...change,
});
const channelWords = (told: Channel, its: Zone | undefined, now: number | null = null) => wordsAt(told, its, now);

test('an open channel says what its room heats to, a closed one that it is warm enough', () => {
  const heats = channelWords(channel(), zone({ target: 21.5, setpoint: 21.5 }));
  assert.deepEqual(heats, {
    flow: 'open',
    valve: 'Valve open',
    why: 'Its room heats to 21.5°',
    type: 'Normally open',
    power: 'no power',
  });
  const warm = channelWords(channel({ valve: 'closed', feed: 'on' }), zone({ current: 21.7, target: 21.5 }));
  assert.equal(warm.why, 'Its room is warm enough: 21.7°, to 21.5°');
  assert.deepEqual([warm.type, warm.power], ['Normally open', 'powered']);
  const guarded = channelWords(channel(), zone({ target: 19, setpoint: 18 }));
  assert.equal(guarded.why, 'Its room heats to 19.0°, the condensation guard’s floor');
  const at = Date.parse('2026-12-24T22:34:00Z');
  const minimum = channelWords(channel(), zone({ current: 21.6, target: 16, switchAt: at }), at - 360_000);
  assert.equal(minimum.why, `Warm enough: closes at ${clock(at)}, in 6 min, as a loop opens for at least 15 min`);
  const blind = channelWords(channel(), zone({ regulation: 'lost', duty: 0.3, switchAt: at }), at - 360_000);
  assert.equal(
    blind.why,
    `No temperature to go by: heating blind, on 30 % of the time. Closes at ${clock(at)}, in 6 min`,
  );
});

test('a duty cycle’s channel says its share and its next switch', () => {
  const at = Date.parse('2026-12-24T22:34:00Z');
  const hallway = zone({ unit: null, control: 'duty_cycle', share: 30, channels: 1, switchAt: at });
  assert.equal(
    channelWords(channel(), hallway).why,
    `Its room has no unit: open 30 % of the time. Open now, closes at ${clock(at)}`,
  );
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
    valve: 'Valve about to open',
    why: 'The minimum open pipe length holds it open',
    type: 'Normally closed',
    power: 'waiting for power',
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
    type: 'Normally open',
    power: 'no power',
  });
  assert.equal(openWords([unused]), null);
  assert.equal(
    openWords([channel(), channel({ valve: 'kept_open' }), channel({ valve: 'closed' }), unused]),
    '2 of 3 open',
  );
});

test('a channel waiting for power moves its valve only once it comes', () => {
  const valve = (change: Partial<Channel>) => channelWords(channel(change), zone()).valve;
  assert.equal(valve({ nc: true, feed: 'waiting' }), 'Valve about to open');
  assert.equal(valve({ valve: 'closed', feed: 'waiting' }), 'Valve about to close');
  assert.equal(valve({ valve: 'kept_open' }), 'Valve held open');
  assert.equal(valve({ valve: 'closed', feed: 'on' }), 'Valve closed');
  const waits = channel({ feed: 'waiting' });
  assert.equal(
    waitingWords([waits, channel(), waits]),
    '2 waiting for power: channels start one at a time, 30 s apart',
  );
  assert.equal(waitingWords([channel()]), null);
});

test('a channel opened or closed by hand says so and until when, one in no zone too', () => {
  const until = 600_000;
  const opened = wordsAt(channel({ test: { until, room: false } }), zone({ regulation: 'ok' }), 20_500);
  assert.deepEqual(
    [opened.flow, opened.valve, opened.why],
    ['open', 'Valve open', `By hand until ${whenWords(until, 20_500)}`],
  );
  const unused = channel({ zone: null, valve: 'closed', feed: 'waiting', turn: 30_000, test: { until, room: false } });
  const words = wordsAt(unused, undefined, 20_000);
  assert.deepEqual(
    [words.flow, words.valve, words.power],
    ['closed', 'Valve about to close in 10 s', 'waiting for power'],
  );
  assert.equal(waitingWords([unused]), '1 waiting for power: channels start one at a time, 30 s apart');
  assert.equal(byHandWords({ until: null, room: false }, 0), 'By hand');
  assert.equal(byHandWords({ until, room: true }, null), `With its whole room, by hand until ${clock(until)}`);
});

test('a channel that waits counts down to its turn, where that is known', () => {
  const valve = (turn: number | null, now: number | null) =>
    wordsAt(channel({ nc: true, feed: 'waiting', turn }), zone(), now).valve;
  assert.equal(valve(60_000, 19_500), 'Valve about to open in 41 s');
  assert.equal(valve(90_000, 20_000), 'Valve about to open in 1:10');
  assert.equal(valve(60_000, 60_000), 'Valve about to open', 'its turn, not told yet');
  assert.equal(valve(60_000, null), 'Valve about to open');
  assert.equal(valve(null, 60_000), 'Valve about to open');
});
