import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import { RESTART_MS, Restart, type RestartState, failedWords, lastErrorWords, runningWords } from './history.ts';
import { device } from './testing.ts';

test('what a device tells of its past, in words', () => {
  const now = Date.UTC(2026, 11, 24, 12);
  assert.equal(runningWords(device('1', { started: now - 3 * 3_600_000 }), now), 'Running for 3 h');
  assert.equal(runningWords(device('1', { started: now + 2000 }), now), 'Running for 0 s', 'a clock a little ahead');
  assert.equal(runningWords(device('1'), now), null);
  assert.equal(runningWords(device('1', { started: now }), null), null);
  assert.equal(runningWords(device('1', { started: now - 60_000, stale: true }), now), null, 'nobody knows');
  assert.equal(lastErrorWords(device('1')), null);
  assert.equal(
    lastErrorWords(device('1', { lastError: { code: 'sensor_fault', at: null } })),
    'A sensor stopped answering',
  );
  assert.equal(lastErrorWords(device('1', { lastError: { code: 'brown_out', at: null } })), 'brown out');
  assert.equal(failedWords(null), null);
  assert.equal(failedWords(0), 'None');
  assert.equal(failedWords(12), '12');
  assert.equal(failedWords(255), '255 or more');
});

/** A restart with its effects in hand: what was asked, how the root answers, and the timers. */
function bench(outcome: Outcome = { kind: 'done' }) {
  const asked: Command[] = [];
  const timers: { ms: number; f: () => void }[] = [];
  let state: RestartState | null = null;
  const restart = new Restart('1-2', {
    ask: (command) => {
      asked.push(command);
      return Promise.resolve(outcome);
    },
    after: (ms, f) => {
      const timer = { ms, f };
      timers.push(timer);
      return () => void timers.splice(timers.indexOf(timer), 1);
    },
  });
  restart.subscribe((now) => (state = now));
  return { restart, asked, timers, phase: () => state?.phase, error: () => state?.error };
}

test('a restart is confirmed, asked once, and over when the device shows a new start', async () => {
  const b = bench();
  b.restart.feed(1_000_000);
  await b.restart.restart();
  assert.deepEqual(b.asked, [], 'not before it was confirmed');
  b.restart.confirm(true);
  assert.equal(b.phase(), 'confirming');
  b.restart.confirm(false);
  assert.equal(b.phase(), 'idle');
  b.restart.confirm(true);
  await b.restart.restart();
  assert.deepEqual(b.asked, [{ type: 'restart', path: '1-2' }]);
  assert.equal(b.phase(), 'waiting');
  b.restart.feed(1_001_000);
  assert.equal(b.phase(), 'waiting', 'the same start, told a second apart');
  b.restart.feed(1_060_000);
  assert.equal(b.phase(), 'done');
  assert.equal(b.timers.length, 1, 'only the one that ends "Restarted"');
  b.timers[0]?.f();
  assert.equal(b.phase(), 'idle');
});

test('a restart refused, or never seen, says so', async () => {
  const refused = bench({ kind: 'refused', reason: 'unreachable' });
  refused.restart.feed(1_000_000);
  refused.restart.confirm(true);
  await refused.restart.restart();
  assert.equal(refused.phase(), 'idle');
  assert.match(refused.error() ?? '', /does not answer/);

  const silent = bench();
  silent.restart.feed(1_000_000);
  silent.restart.confirm(true);
  await silent.restart.restart();
  assert.deepEqual(
    silent.timers.map(({ ms }) => ms),
    [RESTART_MS],
  );
  silent.timers[0]?.f();
  assert.equal(silent.phase(), 'idle');
  assert.match(silent.error() ?? '', /no new start\. One restarted within the last minute may not show another\.$/);
  // Confirming again forgets it.
  silent.restart.confirm(true);
  assert.equal(silent.error(), null);
});

test('without the root’s clock a restart is asked, and not said to have failed or worked', async () => {
  const b = bench();
  b.restart.feed(null);
  b.restart.confirm(true);
  await b.restart.restart();
  assert.deepEqual(b.asked, [{ type: 'restart', path: '1-2' }]);
  assert.equal(b.phase(), 'unseen');
  // The clock is set meanwhile: every device's start is told, which is no restart.
  b.restart.feed(2_000_000);
  assert.equal(b.phase(), 'unseen');
  assert.equal(b.timers.length, 1, 'nothing waits to call it failed');
  b.timers[0]?.f();
  assert.equal(b.phase(), 'idle');
  assert.equal(b.error(), null);
});
