import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Message, PortRollout, Rollout, Update } from './messages.ts';
import { attention } from './attention.ts';
import { device, zone } from './testing.ts';
import { EMPTY, type House, apply } from './tree.ts';
import {
  TRIAL_MS,
  atRest,
  controls,
  isFailure,
  overview,
  phaseWords,
  progress,
  restarts,
  rootFailure,
  release,
  standing,
  standingWords,
  tally,
  updateOf,
  updateTroubles,
  whileLost,
} from './updates.ts';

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
  return { type: 'rollout', path, version: '0.2', paused: false, ports, ...change };
}

function port(state: PortRollout['state'], progress: number | null = null): PortRollout {
  return { state, progress, failed: false, error: null };
}

/** A port whose device failed the image for `error`. */
function failed(error: string | null, state: PortRollout['state'] = 'halted'): PortRollout {
  return { state, progress: null, failed: true, error };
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

/** The card's counts, as they read. */
function counts(h: House): string {
  return tally(overview(h))
    .map(({ word, count }) => `${count} ${word}`)
    .join(', ');
}

test('a house on one version is done, with nothing to say of any device', () => {
  const h = house({}, rollout('root', [port('done'), null, port('done')]), rollout('3', [port('done')]));
  const o = overview(h);
  assert.equal(o.phase, 'done');
  assert.equal(o.current, 4);
  assert.equal(phaseWords(o), 'Every device runs 0.2.');
  assert.ok(o.rows.every((row) => standingWords(row.standing, o.release) === null));
  assert.equal(counts(h), '', 'the sentence says it');
});

test('the root taking an image is the release, and how far it is', () => {
  const taking = update({ state: 'receiving', version: '0.3', received: 300_000, size: 1_500_000 });
  const h = house({}, rollout('root', [port('done'), null, port('done')]), taking);
  assert.equal(release(h), '0.3');
  assert.deepEqual(of(h, 'root'), { kind: 'receiving', progress: 20, version: '0.3' });
  const o = overview(h);
  assert.equal(o.phase, 'receiving');
  assert.equal(o.current, 0);
  assert.equal(counts(h), '1 receiving, 3 waiting');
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
  assert.deepEqual(of(h, 'root'), { kind: 'trying', version: '0.2' });
  assert.deepEqual(of(h, '1'), { kind: 'receiving', progress: 40, version: '0.2' });
  assert.deepEqual(of(h, '3'), { kind: 'holding', version: '0.2' });
  assert.deepEqual(of(h, '3-1'), { kind: 'settling' });
  const o = overview(h);
  assert.equal(o.phase, 'trial');
  assert.equal(counts(h), '1 trying, 1 restarting, 1 receiving, 1 waiting');
  assert.equal(standingWords(of(h, '1'), o.release), 'Receiving 0.2: 40 %');
  assert.equal(standingWords(of(h, '3'), o.release), 'Has 0.2, waiting for the go');
  assert.deepEqual(
    [of(h, '1'), of(h, '3'), of(h, '3-1')].map((s) => progress(s, undefined, 0)),
    [40, 100, null],
  );
});

test('a device sent its image says how long that still takes, and the root how fast it comes too', () => {
  const figures: [number, number][] = [
    [0, 0],
    [20, 2000],
    [40, 4000],
  ];
  const told = figures.reduce(
    (h, [done, at]) =>
      [
        rollout('root', [port('sending', done), null, port('holding', 100)]),
        update({ state: 'receiving', version: '0.3', received: done * 5000, size: 500_000 }),
      ].reduce((to, message) => apply(to, message, at), h),
    house({ '1': '0.1' }),
  );
  const pace = (h: House, path: string) => updateOf(h, path, of(h, path), 4000).pace;
  assert.deepEqual(
    ['root', '1', '3'].map((path) => pace(told, path)),
    ['50 KB/s, about 10 s left', 'about 10 s left', null],
  );
  const whole = [rollout('root', [port('sending', 100), null, null]), update({ state: 'trial', trial: 0 })];
  assert.equal(whole.reduce((h, message) => apply(h, message, 5000), told).transfers.size, 0);
});

test('after the go a device at 100 % tries the release, and one that restarted on it is current', () => {
  const h = house(
    { '1': '0.1', '3-1': '0.1' },
    rollout('root', [port('sending', 100), null, port('settling')]),
    rollout('3', [port('sending', 12)]),
  );
  assert.deepEqual(of(h, '1'), { kind: 'trying', version: '0.2' });
  assert.deepEqual(of(h, '3'), { kind: 'current' }, 'its coordinator still waits, and the feed already shows it');
  assert.deepEqual(of(h, '3-1'), { kind: 'receiving', progress: 12, version: '0.2' });
  assert.equal(overview(h).phase, 'rolling');
  assert.equal(counts(h), '2 done, 1 trying, 1 receiving');
});

test('the counts tell a turn still to come from one that does not come by itself', () => {
  const old = { '1': '0.1', '3-1': '0.1' };
  assert.equal(counts(house(old)), '2 done, 2 behind');
  const cut: PortRollout = { ...port('settling'), error: 'cut_off' };
  assert.equal(counts(house(old, rollout('root', [cut, null, port('done')]))), '2 done, 2 waiting');
  const paused = rollout('root', [port('paused'), null, port('done')], { paused: true });
  assert.equal(counts(house(old, paused, rollout('3', [port('paused')], { paused: true }))), '2 done, 2 paused');
  const unknown = house({ '1': '0.1', '3-1': null }, rollout('root', [port('sending', 5), null, port('done')]));
  assert.equal(counts(unknown), '2 done, 1 receiving, 1 not known yet');
});

test('a device that failed halts the rollout, named with why, and every other says that it is held back', () => {
  const h = house(
    { '1': '0.1', '3-1': '0.1' },
    zone({ zone: 0, unit: '1', name: 'Bath' }),
    zone({ zone: 1, unit: '3-1', name: 'Attic' }),
    rollout('root', [port('halted'), null, port('halted')]),
    rollout('3', [failed('trial_not_answered')]),
  );
  assert.deepEqual(of(h, '3-1'), { kind: 'failed', error: 'trial_not_answered', version: '0.2' });
  assert.equal(
    standingWords(of(h, '3-1'), '0.2'),
    'Went back to its old firmware from 0.2: on the new image it never answered its coordinator',
  );
  assert.deepEqual(of(h, '1'), { kind: 'halted' });
  assert.deepEqual(of(h, '3'), { kind: 'current' }, 'it runs the release: only its rollout is held');
  const o = overview(h);
  assert.equal(o.phase, 'halted');
  assert.equal(counts(h), '2 done, 1 failed, 1 held back');
  assert.deepEqual(
    tally(o).map(({ bad }) => bad),
    [false, true, false],
  );
  assert.equal(
    phaseWords(o),
    'Attic did not take 0.2, so the rollout is halted: the other devices keep the version they run. ' +
      'Try again, or install another release.',
  );
});

test('two devices of one coordinator that failed each keep their own reason', () => {
  const h = house(
    { '3-1': '0.1' },
    device('3-2', { firmware: '0.1' }),
    rollout('root', [port('halted'), null, port('halted')]),
    rollout('3', [failed('trial_reset'), failed('silent')]),
  );
  assert.equal(
    standingWords(of(h, '3-1'), '0.2'),
    'Went back to its old firmware from 0.2: it restarted by itself while it tried the new image',
  );
  assert.equal(
    standingWords(of(h, '3-2'), '0.2'),
    'Lost while it started 0.2: it has not answered since it restarted into it. Check its power and its cable',
  );
  assert.deepEqual(overview(h).failed, ['The room unit on port 3.1', 'The room unit on port 3.2']);
  assert.match(phaseWords(overview(h)), /^The room unit on port 3.1 and the room unit on port 3.2 did not take 0.2/);
  // Nothing said why, or a reason this page does not know.
  assert.equal(standingWords({ kind: 'failed', error: null, version: null }, '0.2'), 'Did not take 0.2');
  assert.equal(
    standingWords({ kind: 'failed', error: 'some_new_reason', version: '0.2' }, '0.2'),
    'Did not take 0.2: some new reason',
  );
});

// Bench, 18.12.2026: K2 confirmed a release after its coordinator had given up on it.
test('a device given up on that runs the release after all is current, and the halt is said to end', () => {
  const h = house({}, rollout('root', [port('halted'), null, failed('silent')]));
  assert.deepEqual(of(h, '3'), { kind: 'current' });
  const o = overview(h);
  assert.deepEqual([o.phase, o.current], ['halted', 4]);
  assert.equal(counts(h), '');
  assert.match(phaseWords(o), /^Every device runs 0.2, but one was given up on/);
  assert.equal(updateTroubles(h)[0]?.severity, 'note');
});

// Bench, 21.12.2026: a unit was lost in its trial of 0.156, its last reading from it, and the page read "4 of 4 run
// 0.156" above "A device did not take 0.156".
test('a device lost in its trial does not run the release, whatever it said last', () => {
  const h = house(
    {},
    rollout('root', [port('halted'), null, failed('silent')]),
    device('3', { kind: 'coordinator', firmware: '0.2', stale: true }),
  );
  assert.deepEqual(of(h, '3'), { kind: 'failed', error: 'silent', version: '0.2' });
  const o = overview(h);
  assert.equal(o.current, 3);
  assert.match(phaseWords(o), /^The coordinator on port 3 did not take 0.2/);
  assert.match(standingWords(of(h, '3'), '0.2') ?? '', /Check its power and its cable$/);
  const loft = device('3', { kind: 'coordinator', firmware: '0.2', stale: true, name: 'loft' });
  const named = house({}, rollout('root', [port('halted'), null, failed('silent')]), loft);
  assert.match(phaseWords(overview(named)), /^loft did not take 0.2/, 'by its name, as it is written');
});

// A child coordinator holds its own rollout for a halt above it, and tells that as a pause.
test('below a coordinator that went back to its old release its units are held back, not paused', () => {
  const h = house(
    { '3': '0.1', '3-1': '0.1' },
    rollout('root', [port('halted'), null, failed('trial_reset')]),
    rollout('3', [port('paused')], { version: '0.1', paused: true }),
  );
  assert.deepEqual(of(h, '3-1'), { kind: 'halted' });
  assert.equal(standingWords(of(h, '3-1'), '0.2'), 'Held back from 0.2');
});

// Bench, 21.12.2026: K2, back on 0.151, sent its unit on 0.152 its own 0.151, and the page read "Receiving 0.152".
test('a unit is sent its coordinator’s own release, which the page names', () => {
  const at = (p: PortRollout) =>
    house(
      { '3': '0.1' },
      rollout('root', [port('done'), null, port('sending', 6)]),
      rollout('3', [p], { version: '0.1' }),
    );
  assert.equal(standingWords(of(at(port('sending', 21)), '3-1'), '0.2'), 'Receiving 0.1: 21 %');
  assert.equal(standingWords(of(at(port('holding', 100)), '3-1'), '0.2'), 'Has 0.1, waiting for the go');
  // For a moment after a retry the child still holds its own rollout: nobody paused it.
  const child = house(
    { '3-1': '0.1' },
    rollout('root', [port('done')]),
    rollout('3', [port('paused')], { paused: true }),
  );
  assert.deepEqual(of(child, '3-1'), { kind: 'halted' });
});

// Bench, 21.12.2026: with 0.153 halted, the root was sent 0.154, and the page read "Living room and Bedroom did not
// take 0.154", which nobody had offered them.
test('a halt of the release before says nothing of the one the root takes', () => {
  const h = house(
    { '3-1': '0.1' },
    rollout('root', [port('done'), null, port('halted')]),
    rollout('3', [{ ...port('halted'), failed: true, error: 'trial_port' }, port('paused')], { paused: true }),
  );
  assert.equal(overview(h).phase, 'halted');
  const next = house({ '3-1': '0.1' }, ...[...h.rollouts.values()]);
  next.update = { ...update({ state: 'receiving', version: '0.3', received: 10, size: 1000 }) };
  const o = overview(next);
  assert.equal(o.phase, 'receiving');
  assert.deepEqual(o.failed, []);
  assert.deepEqual(updateTroubles(next), []);
  assert.equal(standingWords(of(next, '3-1'), o.release), 'Not on 0.3');
  // The root runs it and sends it to the coordinator, whose own rollout is still the halted one.
  const sent = house(
    { root: '0.3', '3': '0.2', '3-1': '0.1' },
    ...[...h.rollouts.values()].filter((r) => r.path !== 'root'),
    rollout('root', [null, null, port('sending', 13)], { version: '0.3' }),
  );
  assert.equal(overview(sent).phase, 'rolling');
  assert.equal(standingWords(of(sent, '3-1'), '0.3'), 'Not on 0.3');
});

// Bench, 21.12.2026: a unit still trying 0.151 as 0.153 came read "Stopped answering".
test('a unit still trying an earlier image did not stop answering', () => {
  const busy: PortRollout = { state: 'settling', progress: null, failed: false, error: 'on_trial' };
  const h = house({ '1': '0.1' }, rollout('root', [busy]));
  assert.deepEqual(of(h, '1'), { kind: 'on_trial' });
  assert.equal(standingWords(of(h, '1'), '0.2'), 'Finishing an earlier update; 0.2 comes next');
  assert.equal(overview(h).phase, 'rolling');
});

test('a transfer that broke off says that it is sent again, not that the device restarts', () => {
  const cut: PortRollout = { state: 'settling', progress: null, failed: false, error: 'cut_off' };
  const h = house({ '1': '0.1', '3': '0.1' }, rollout('root', [cut, null, port('sending', 40)]));
  assert.deepEqual(of(h, '1'), { kind: 'cut_off' });
  assert.equal(
    standingWords(of(h, '1'), '0.2'),
    'Stopped answering while it was sent 0.2: it is sent the rest by itself, at most ten minutes after it answers again',
  );
  assert.equal(overview(h).phase, 'rolling', 'another device is still sent it');
  assert.deepEqual(updateTroubles(h), [], 'the silent device is in the list itself');
  const alone = house({ '1': '0.1' }, rollout('root', [cut, null, port('done')]));
  assert.equal(overview(alone).phase, 'waiting');
  assert.equal(
    phaseWords(overview(alone)),
    'The room unit on port 1 stopped answering while being sent 0.2, and gets the rest by itself, at most ten minutes after it answers again.',
  );
});

test('a failed update is said once in what wants a look, whatever number of coordinators raise it', () => {
  const flag = { errors: ['update_failed'] };
  const h = [
    device('root', { kind: 'coordinator', firmware: '0.2', ...flag }),
    device('3', { kind: 'coordinator', ...flag }),
  ].reduce(
    (now, m) => apply(now, m, 0),
    house({ '3-1': '0.1' }, rollout('root', [port('halted')]), rollout('3', [failed('trial_reset')])),
  );
  // Its units are in no room, which is said of each beside it.
  const said = attention(h, null).filter((item) => item.severity === 'wait' && !item.about.startsWith('Room unit'));
  assert.deepEqual(said, [
    {
      severity: 'wait',
      about: 'Update',
      text: 'The room unit on port 3.1 did not take 0.2: the rollout is halted',
      route: { view: 'devices' },
    },
  ]);
  assert.deepEqual(updateTroubles(house({})), []);
  const paused = house({ '1': '0.1' }, rollout('root', [port('paused')], { paused: true }));
  assert.deepEqual(updateTroubles(paused), [{ severity: 'note', text: 'The rollout of 0.2 is paused' }]);
});

// Review, 21.12.2026: with 0.2 halted the owner installed 0.3, the root went back from it, and the page read as before.
test('an image that failed on the root is told beside a halt or a pause of the rollout', () => {
  const ports = [port('halted'), null, port('halted')];
  const below = rollout('3', [failed('trial_reset')]);
  for (const [state, error, words] of [
    ['idle', 'trial_reset', /^The root tried 0.3 and went back: it restarted by itself/],
    ['failed', 'signature', /^The root did not take 0.3: the image is not signed/],
  ] as const) {
    const h = house({ '3-1': '0.1' }, rollout('root', ports), below, update({ state, error, version: '0.3' }));
    const o = overview(h);
    assert.equal(o.phase, 'halted');
    assert.match(rootFailure(o) ?? '', words);
    assert.match(phaseWords(o), /^The room unit on port 3.1 did not take 0.2/);
    const [first, second] = updateTroubles(h);
    assert.match(first?.text ?? '', words);
    assert.match(second?.text ?? '', /the rollout is halted$/);
  }
  const paused = house(
    { '1': '0.1' },
    rollout('root', [port('paused')], { paused: true }),
    update({ state: 'failed', error: 'signature', version: '0.3' }),
  );
  assert.equal(updateTroubles(paused).length, 2);
});

test('a coordinator’s failed update is left out of the list only where a halt says it', () => {
  const flagged = device('3', { kind: 'coordinator', firmware: '0.1', errors: ['update_failed'] });
  const about = (...m: Parameters<typeof house>[1][]) =>
    attention(house({}, flagged, ...m), null).filter((item) => item.route.view === 'device' && item.route.path === '3')
      .length;
  assert.equal(about(rollout('root', [port('paused'), null, port('paused')], { paused: true })), 1);
  assert.equal(about(rollout('root', [port('halted'), null, port('halted')])), 0);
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

// Bench, 21.12.2026: the root restarts before the feed can say that it has the image, and the page stayed at
// "The root is receiving 0.150: 99 %" for the minute the root was away.
test('a feed lost at the end of the root’s transfer means that the root restarts into the image', () => {
  const at = (received: number) => house({}, update({ state: 'receiving', version: '0.3', received, size: 1000 }));
  const o = overview(whileLost(at(990)));
  assert.equal(o.phase, 'ready');
  assert.equal(standingWords(of(whileLost(at(990)), 'root'), o.release), 'Restarting');
  assert.match(phaseWords(o, false), /^The root has 0.3 and restarts into it\. This page loses it/);
  assert.equal(overview(whileLost(at(400))).phase, 'receiving', 'the network’s fault, as far as the page knows');
  const trying = house({}, update({ state: 'trial' }));
  assert.match(phaseWords(overview(whileLost(trying)), false), /^The root was trying 0.2 when this page lost it/);
  assert.match(phaseWords(overview(trying)), /^The root is trying 0.2/);
});

// Bench, 21.12.2026: a forged 0.150 refused by a root on 0.149 read "The root did not take 0.149" and "3 of 4 run
// 0.149", with a pause offered for a rollout that there was not.
test('an image the root refused is named, and the release stays the one every device runs', () => {
  const h = house(
    {},
    rollout('root', [port('done'), null, port('done')]),
    update({ state: 'failed', error: 'signature', version: '0.3' }),
  );
  const o = overview(h);
  assert.deepEqual([o.release, o.phase, o.current], ['0.2', 'refused', 4]);
  assert.equal(
    phaseWords(o),
    'The root did not take 0.3: the image is not signed with the release key. Every device stays on 0.2.',
  );
  assert.ok(isFailure(of(h, 'root')) && !isFailure(of(h, '1')));
  assert.equal(updateTroubles(h)[0]?.text, 'The root did not take 0.3: the image is not signed with the release key');
});

// Review, 21.12.2026: back on its old image the root had no image's version to tell, and the page named the one
// it runs as the one it did not take: "The root did not take 0.2", in red, with every device on 0.2.
test('a root back on its old image names the one it tried, and runs the release', () => {
  const back = house(
    {},
    rollout('root', [port('done'), null, port('done')]),
    update({ error: 'trial_reset', version: '0.3' }),
  );
  assert.deepEqual(of(back, 'root'), { kind: 'back', error: 'trial_reset', version: '0.3' });
  const o = overview(back);
  assert.deepEqual([o.release, o.phase, o.current], ['0.2', 'refused', 4]);
  assert.equal(
    phaseWords(o),
    'The root tried 0.3 and went back: it restarted by itself while it tried the new image. Every device stays on 0.2.',
  );
  assert.equal(
    standingWords(of(back, 'root'), o.release),
    'Went back from 0.3: it restarted by itself while it tried the new image',
  );
});

test('a coordinator’s rollout goes with it, and a feed opened again drops those it did not send', () => {
  const hello: Message = { type: 'hello', firmware: [0, 2], protocol: [1, 1], login: 0, page: null };
  const clock: Message = { type: 'clock', utc: 0, down: false };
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

test('a root lost with its image whole restarts, said or not, for as long as a restart takes', () => {
  const at = (received: number) => house({}, update({ state: 'receiving', version: '0.3', received, size: 1000 }));
  const lost = (restarting: boolean) => ({ kind: 'lost', since: 0, retryAt: 0, restarting }) as const;
  assert.equal(restarts(lost(true), at(0), 1000), true, 'it said so');
  assert.equal(restarts(lost(false), at(990), 1000), true);
  assert.equal(restarts(lost(false), at(400), 1000), false);
  assert.equal(restarts(lost(false), at(990), 120_000), false, 'gone for too long');
  assert.equal(restarts({ kind: 'live' }, at(990), 1000), false);
});

// Bench, 22.12.2026: 0.172 uploaded with nothing on the root's cable.
test('a root that went back unasked is not said to have a coordinator', () => {
  const o = overview(house({}, update({ state: 'idle', error: 'trial_not_answered', version: '0.3' })));
  assert.match(
    rootFailure(o) ?? '',
    /^The root tried 0.3 and went back: on the new image it did not get onto its Wi-Fi/,
  );
});

test('the release’s card is a line only while every device runs it and nothing is held', () => {
  assert.equal(atRest(overview(house({}))), true);
  const held = rollout('root', [port('done'), null, port('done')], { paused: true });
  assert.equal(atRest(overview(house({}, held))), false, 'done, and held for the next one');
  assert.equal(atRest(overview(house({ '1': '0.1' }))), false);
  const refused = update({ state: 'failed', error: 'signature', version: '0.3' });
  assert.equal(atRest(overview(house({}, refused))), false);
});

// Review, 22.12.2026: the card's rules were worked out in its component, with no test.
test('the release’s card offers what fits the phase', () => {
  const none = { retry: false, hold: null, dismiss: false, choose: false };
  const of = (h: House) => controls(overview(h), 'idle');
  const old = { '1': '0.1' };
  assert.deepEqual(of(house({})), { ...none, choose: true }, 'at rest');
  assert.deepEqual(of(house(old)), { ...none, hold: 'pause', choose: true }, 'behind');
  const sending = house(old, rollout('root', [port('sending', 40)]));
  assert.deepEqual(of(sending), { ...none, hold: 'pause' }, 'rolling');
  const trial = house(old, update({ state: 'trial', trial: 5 }));
  assert.deepEqual(of(trial), { ...none, hold: 'pause' }, 'the root’s trial');
  const paused = house(old, rollout('root', [port('paused')], { paused: true }));
  assert.deepEqual(of(paused), { ...none, hold: 'resume', choose: true }, 'paused');
  const halted = house(old, rollout('root', [failed('trial_reset')]));
  assert.deepEqual(of(halted), { ...none, retry: true, choose: true }, 'halted');
  const cut: PortRollout = { ...port('settling'), error: 'cut_off' };
  assert.deepEqual(of(house(old, rollout('root', [cut]))), { ...none, retry: true, hold: 'pause', choose: true });
  const refused = house({}, update({ state: 'failed', error: 'signature', version: '0.3' }));
  assert.deepEqual(of(refused), { ...none, dismiss: true, choose: true }, 'refused');
});

test('while this page sends a release the card does not offer to pause it, beside "Stop"', () => {
  const taking = update({ state: 'receiving', version: '0.3', received: 10, size: 100 });
  const o = overview(house({}, taking));
  for (const kind of ['sending', 'stopping'] as const) assert.equal(controls(o, kind).hold, null, kind);
  assert.equal(controls(o, 'idle').hold, 'pause', 'sent from elsewhere');
  const held = rollout('root', [null], { paused: true });
  assert.equal(controls(overview(house({}, held, taking)), 'sending').hold, 'resume', 'a pause can still be ended');
});
