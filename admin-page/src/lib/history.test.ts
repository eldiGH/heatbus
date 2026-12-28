import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Command, Outcome } from './control.ts';
import {
  RESTART_MS,
  Restart,
  type RestartState,
  Sources,
  crashWhen,
  crashWords,
  failedWords,
  hex,
  lastErrorWords,
  runningWords,
} from './history.ts';
import type { Crash } from './messages.ts';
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

test("a device's last crash, in words", () => {
  const panic: Crash = { kind: 'panic', version: '0.244', ran: 20, starts: 1, place: 0x9c3a12f0, line: 512 };
  assert.equal(crashWords(panic, null), 'It stopped itself at line 512 of the file 9c3a12f0');
  assert.equal(
    crashWords(panic, 'heatbus/crates/node/src/poll/mod.rs'),
    'It stopped itself at heatbus/crates/node/src/poll/mod.rs, line 512',
  );
  assert.equal(crashWhen(panic), 'Before its last start, on 0.244, after running for 20 s');
  const fault: Crash = { kind: 'fault', version: null, ran: 65_535, starts: 3, place: 0x1000a2c4, line: 0 };
  assert.equal(crashWords(fault, null), 'The processor faulted at address 0x1000a2c4');
  assert.equal(crashWhen(fault), '3 starts ago, after running for 18 h or more');
  const hang: Crash = { kind: 'hang', version: '0.243', ran: 7300, starts: 255, place: 0, line: 0 };
  assert.equal(crashWords(hang, null), 'Its watchdog reset it, and it kept no record of where');
  assert.equal(crashWhen(hang), '255 or more starts ago, on 0.243, after running for 2 h');
  assert.equal(hex(0x1f), '0000001f');
});

test('a file is asked of the root once, and again where no answer came', async () => {
  const asked: string[] = [];
  let answer: string | null | undefined = undefined;
  const sources = new Sources((path) => {
    asked.push(path);
    return Promise.resolve(answer);
  });
  assert.equal(await sources.name(0x9c3a12f0), null, 'no answer');
  answer = 'src/main.rs';
  assert.equal(await sources.name(0x9c3a12f0), 'src/main.rs', 'asked again');
  assert.equal(await sources.name(0x9c3a12f0), 'src/main.rs');
  assert.deepEqual(asked, ['/place/9c3a12f0', '/place/9c3a12f0']);
  // A file the root's image does not hold is not searched for twice.
  answer = null;
  assert.equal(await sources.name(0xdeadbeef), null);
  assert.equal(await sources.name(0xdeadbeef), null);
  assert.equal(asked.length, 3);
  const failing = new Sources(() => Promise.reject(new Error('offline')));
  assert.equal(await failing.name(1), null);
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
  b.restart.feed({ started: 1_000_000, restarts: null });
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
  b.restart.feed({ started: 1_001_000, restarts: null });
  assert.equal(b.phase(), 'waiting', 'the same start, told a second apart');
  b.restart.feed({ started: 1_060_000, restarts: null });
  assert.equal(b.phase(), 'done');
  assert.equal(b.timers.length, 1, 'only the one that ends "Restarted"');
  b.timers[0]?.f();
  assert.equal(b.phase(), 'idle');
});

test('a restart refused, or never seen, says so', async () => {
  const refused = bench({ kind: 'refused', reason: 'unreachable' });
  refused.restart.feed({ started: 1_000_000, restarts: null });
  refused.restart.confirm(true);
  await refused.restart.restart();
  assert.equal(refused.phase(), 'idle');
  assert.match(refused.error() ?? '', /does not answer/);

  const silent = bench();
  silent.restart.feed({ started: 1_000_000, restarts: null });
  silent.restart.confirm(true);
  await silent.restart.restart();
  assert.deepEqual(
    silent.timers.map(({ ms }) => ms),
    [RESTART_MS],
  );
  silent.timers[0]?.f();
  assert.equal(silent.phase(), 'idle');
  assert.match(silent.error() ?? '', /no new start\.$/);
  // Confirming again forgets it.
  silent.restart.confirm(true);
  assert.equal(silent.error(), null);
});

test('without its clock the root’s own restart is asked, and not said to have failed or worked', async () => {
  const b = bench();
  b.restart.feed({ started: null, restarts: null });
  b.restart.confirm(true);
  await b.restart.restart();
  assert.equal(b.asked.length, 1);
  assert.equal(b.phase(), 'unseen');
  // The clock is set meanwhile: every device's start is told, which is no restart.
  b.restart.feed({ started: 2_000_000, restarts: null });
  assert.equal(b.phase(), 'unseen');
  assert.equal(b.timers.length, 1, 'nothing waits to call it failed');
  b.timers[0]?.f();
  assert.equal(b.phase(), 'idle');
  assert.equal(b.error(), null);
});

test('a restart the root counted is over, though its clock is not set or the start before was just now', async () => {
  for (const started of [null, 1_000_000]) {
    const b = bench();
    b.restart.feed({ started, restarts: 2 });
    b.restart.confirm(true);
    await b.restart.restart();
    assert.equal(b.phase(), 'waiting');
    // The clock is set meanwhile, which is no restart.
    b.restart.feed({ started: 1_002_000, restarts: 2 });
    assert.equal(b.phase(), 'waiting');
    b.restart.feed({ started: 1_004_000, restarts: 3 });
    assert.equal(b.phase(), 'done');
  }
  // The count begins again at 0 where the root lists the device anew.
  const b = bench();
  b.restart.feed({ started: null, restarts: 2 });
  b.restart.confirm(true);
  await b.restart.restart();
  b.restart.feed({ started: null, restarts: 0 });
  assert.equal(b.phase(), 'done');
});
