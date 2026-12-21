import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Message, PortRollout, Rollout, Update } from './messages.ts';
import { device } from './testing.ts';
import { EMPTY, type House, apply } from './tree.ts';
import { TRIAL_MS, failureWords, overview, phaseWords, progress, release, standing, standingWords } from './updates.ts';

/** A house of a root and a child coordinator on its port 3, a unit on the root's port 1 and one on the child's. */
function house(firmware: Record<string, string | null>, ...messages: Message[]): House {
  const devices: Message[] = [
    device('root', { kind: 'coordinator', firmware: firmware.root ?? '0.2' }),
    device('1', { firmware: firmware['1'] ?? '0.2' }),
    device('3', { kind: 'coordinator', firmware: firmware['3'] ?? '0.2' }),
    device('3-1', { firmware: firmware['3-1'] === undefined ? '0.2' : firmware['3-1'] }),
  ];
  return [...devices, ...messages].reduce((h, m) => apply(h, m, 0), EMPTY);
}

function rollout(path: string, ports: (PortRollout | null)[], change: Partial<Rollout> = {}): Rollout {
  const last = { device: null, outcome: 'none', error: 'none' };
  return { type: 'rollout', path, version: '0.2', paused: false, ports, last, ...change };
}

function port(state: PortRollout['state'], progress: number | null = null, failed = false): PortRollout {
  return { state, progress, failed };
}

function update(change: Partial<Update>): Update {
  return { type: 'update', state: 'idle', error: 'none', version: null, received: 0, size: 0, trial: null, ...change };
}

/** The standing of the device at `path`. */
function of(h: House, path: string) {
  const d = h.devices.get(path);
  assert.ok(d);
  return standing(h, d);
}

test('a house on one version is done, with nothing to say of any device', () => {
  const h = house({}, rollout('root', [port('done'), null, port('done')]), rollout('3', [port('done')]));
  const o = overview(h);
  assert.equal(o.phase, 'done');
  assert.equal(o.current, 4);
  assert.equal(phaseWords(o), 'Every device runs 0.2.');
  assert.ok(o.rows.every((row) => standingWords(row.standing, o.release) === null));
});

test('the root taking an image is the release, and how far it is', () => {
  const taking = update({ state: 'receiving', version: '0.3', received: 300_000, size: 1_500_000 });
  const h = house({}, rollout('root', [port('done'), null, port('done')]), taking);
  assert.equal(release(h), '0.3');
  assert.deepEqual(of(h, 'root'), { kind: 'receiving', progress: 20 });
  const o = overview(h);
  assert.equal(o.phase, 'receiving');
  assert.equal(o.current, 0);
  assert.equal(phaseWords(o), 'The root is receiving 0.3: 20 %.');
  assert.equal(overview(house({}, update({ state: 'ready', version: '0.3' }))).phase, 'ready');
});

test('while the root tries the release, each device says what its coordinator does with it', () => {
  const old = { '1': '0.1', '3': '0.1', '3-1': '0.1' };
  const h = house(
    old,
    update({ state: 'trial' }),
    rollout('root', [port('sending', 40), null, port('holding', 100)]),
    rollout('3', [port('settling')], { version: '0.1' }),
  );
  assert.equal(release(h), '0.2');
  assert.deepEqual(of(h, 'root'), { kind: 'trying' });
  assert.deepEqual(of(h, '1'), { kind: 'receiving', progress: 40 });
  assert.deepEqual(of(h, '3'), { kind: 'holding' });
  assert.deepEqual(of(h, '3-1'), { kind: 'settling' });
  const o = overview(h);
  assert.equal(o.phase, 'trial');
  assert.equal(standingWords(of(h, '1'), o.release), 'Receiving 0.2: 40 %');
  assert.equal(standingWords(of(h, '3'), o.release), 'Has 0.2, waiting for the go');
  assert.deepEqual(
    [of(h, '1'), of(h, '3'), of(h, '3-1')].map((s) => progress(s, undefined, 0)),
    [40, 100, null],
  );
});

test('after the go a device at 100 % tries the release, and one that restarted on it is current', () => {
  const h = house(
    { '1': '0.1', '3-1': '0.1' },
    rollout('root', [port('sending', 100), null, port('settling')]),
    rollout('3', [port('sending', 12)]),
  );
  assert.deepEqual(of(h, '1'), { kind: 'trying' });
  assert.deepEqual(of(h, '3'), { kind: 'current' }, 'its coordinator still waits, and the feed already shows it');
  assert.deepEqual(of(h, '3-1'), { kind: 'receiving', progress: 12 });
  assert.equal(overview(h).phase, 'rolling');
});

test('a device that failed halts the rollout, and says why where its coordinator’s last offer was its own', () => {
  const last = { device: '3-1', outcome: 'rolled_back', error: 'trial_not_answered' };
  const h = house(
    { '1': '0.1', '3-1': '0.1' },
    rollout('root', [port('halted'), null, port('halted')]),
    rollout('3', [port('halted', null, true)], { last }),
  );
  const failed = of(h, '3-1');
  assert.deepEqual(failed, { kind: 'failed', outcome: 'rolled_back', error: 'trial_not_answered' });
  assert.equal(
    standingWords(failed, '0.2'),
    'Did not take 0.2: on the new image it never answered its coordinator, and it went back to its old firmware',
  );
  assert.deepEqual(of(h, '1'), { kind: 'halted' });
  assert.deepEqual(of(h, '3'), { kind: 'current' }, 'it runs the release: only its rollout is held');
  assert.equal(overview(h).phase, 'halted');
  // Another's offer since: the flag stays, the reason is no longer known.
  const other = house({ '3-1': '0.1' }, rollout('3', [port('done', null, true)], { last: { ...last, device: '3-2' } }));
  assert.deepEqual(of(other, '3-1'), { kind: 'failed', outcome: null, error: null });
  assert.equal(standingWords(of(other, '3-1'), '0.2'), 'Did not take 0.2');
  assert.equal(failureWords({ kind: 'failed', outcome: 'failed', error: 'some_new_reason' }), 'some new reason');
});

test('a held rollout says so while something waits, and not once every device runs the release', () => {
  const held = house({ '1': '0.1' }, rollout('root', [port('paused'), null, port('done')], { paused: true }));
  assert.deepEqual(of(held, '1'), { kind: 'paused' });
  assert.equal(overview(held).phase, 'paused');
  const idle = house({}, rollout('root', [port('done'), null, port('done')], { paused: true }));
  assert.equal(overview(idle).phase, 'done');
  assert.equal(overview(idle).paused, true, 'still held, for the button');
});

test('a device on another version with nothing under way is behind; one not read is unknown', () => {
  const h = house({ '1': '0.1', '3-1': null }, rollout('root', [port('done'), null, port('done')]));
  assert.deepEqual(of(h, '1'), { kind: 'behind' });
  assert.deepEqual(of(h, '3-1'), { kind: 'unknown' });
  assert.equal(overview(h).phase, 'behind');
  assert.equal(overview(house({ '1': '0.1' })).phase, 'behind', 'a root that tells no rollout');
});

test('the root says why it did not take an image, or went back to its old one', () => {
  const refused = house({}, update({ state: 'failed', error: 'signature', version: '0.3' }));
  assert.equal(overview(refused).phase, 'refused');
  assert.equal(
    phaseWords(overview(refused)),
    'The root did not take 0.3: the image is not signed with the release key.',
  );
});

// Review, 21.12.2026: back on its old image the root has no image's version to tell, and the page named the one
// it runs as the one it did not take: "The root did not take 0.2", in red, with every device on 0.2.
test('a root back on its old image is not said to have refused the version it runs', () => {
  const back = house({ '1': '0.2' }, rollout('root', [port('done')]), update({ error: 'trial_reset' }));
  assert.deepEqual(of(back, 'root'), { kind: 'back', error: 'trial_reset' });
  const o = overview(back);
  assert.deepEqual([o.release, o.phase, o.current], ['0.2', 'refused', 4], 'it runs the release it runs');
  assert.equal(
    phaseWords(o),
    'The root tried a new image and went back to 0.2: it restarted while it tried the new image.',
  );
  assert.equal(
    standingWords(of(back, 'root'), o.release),
    'Went back to 0.2 after a new image: it restarted while it tried the new image',
  );
});

test('a coordinator’s rollout goes with it, and a feed opened again drops those it did not send', () => {
  const hello: Message = { type: 'hello', firmware: [0, 2], protocol: [1, 1], login: 0 };
  const clock: Message = { type: 'clock', utc: 0 };
  let h = house({}, rollout('root', []), rollout('3', []));
  h = apply(h, { type: 'gone', what: { path: '3' } }, 1);
  assert.deepEqual([...h.rollouts.keys()], ['root']);
  h = [rollout('3', []), hello, clock, device('root', { kind: 'coordinator' }), rollout('root', []), clock].reduce(
    (now, m) => apply(now, m, 2),
    h,
  );
  assert.deepEqual([...h.rollouts.keys()], ['root']);
});

test('a trial is counted by its time: the root’s from what it says, another device’s from when the page saw it', () => {
  // The root says at 100 s on the page's clock that it has tried for 9 s.
  let h = apply(house({ '1': '0.1' }), update({ state: 'trial', trial: 9 }), 100_000);
  assert.equal(h.trials.get('root'), 91_000);
  h = apply(h, update({ state: 'trial', trial: 12 }), 102_500);
  assert.equal(h.trials.get('root'), 91_000, 'fixed by the first telling');
  assert.equal(progress(of(h, 'root'), h.trials.get('root'), 91_000 + TRIAL_MS / 2), 50);
  assert.equal(progress(of(h, 'root'), h.trials.get('root'), 91_000 + 2 * TRIAL_MS), 100, 'full until it confirms');
  assert.equal(progress(of(h, 'root'), undefined, 0), null, 'a root that does not say');
  // A device is sent the image, then boots it: its trial begins when its port reads 100 %.
  h = apply(h, rollout('root', [port('sending', 99)]), 110_000);
  assert.equal(h.trials.get('1'), undefined);
  h = apply(h, rollout('root', [port('sending', 100)]), 111_000);
  h = apply(h, rollout('root', [port('sending', 100)], { paused: true }), 115_000);
  assert.equal(h.trials.get('1'), 111_000);
  assert.equal(progress(of(h, '1'), h.trials.get('1'), 120_000), 20);
  // Below a child, by its coordinator's path.
  h = apply(h, rollout('3', [port('sending', 100)]), 112_000);
  assert.equal(h.trials.get('3-1'), 112_000);
  // Over: confirmed, or back on its old image.
  h = apply(h, rollout('root', [port('settling')]), 160_000);
  h = apply(h, update({}), 160_000);
  assert.deepEqual([...h.trials.keys()], ['3-1']);
});
