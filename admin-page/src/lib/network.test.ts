import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import type { Network } from './messages.ts';
import {
  TRIAL_MS,
  type TrialState,
  WifiTrial,
  ntpCommand,
  ntpError,
  ssidError,
  triedWords,
  wifiCommand,
  wifiPasswordError,
} from './network.ts';

const HOME: Network = {
  type: 'network',
  wifi: 'Home',
  open: false,
  state: 'online',
  address: '192.0.2.20',
  ntp: null,
  ntp_source: 'dhcp',
  ntp_address: '192.0.2.1',
  scans: 0,
  trying: false,
  tried: null,
};

test('texts go in base64, as the root’s flat JSON has no escapes', () => {
  assert.deepEqual(ntpCommand(' ntp.example '), { type: 'ntp', server: btoa('ntp.example') });
  const { ssid, password } = wifiCommand('Łąka, "2" ', '');
  const bytes = Uint8Array.from(atob(ssid), (c) => c.charCodeAt(0));
  assert.equal(new TextDecoder().decode(bytes), 'Łąka, "2" ', 'a space at its end is the name’s');
  assert.equal(password, '', 'an open network');
});

test('only what the root takes is sent', () => {
  assert.equal(ntpError(''), null);
  assert.equal(ntpError('192.168.1.1'), null);
  assert.ok(ntpError('two words') && ntpError('n'.repeat(65)));
  assert.equal(ssidError('ł'.repeat(16)), null);
  assert.ok(ssidError('') && ssidError('ł'.repeat(17)) && ssidError('a\tb'));
  for (const good of ['12345678', 'x'.repeat(63), 'aF'.repeat(32)]) assert.equal(wifiPasswordError(good), null);
  for (const bad of ['', '1234567', 'hasło hasło', 'x'.repeat(64), 'a'.repeat(65)]) assert.ok(wifiPasswordError(bad));
});

/** A trial whose ask ends as `outcome`, at 1000 on the page's clock. */
function trial(outcome: Outcome): { trial: WifiTrial; state: () => TrialState } {
  const trial = new WifiTrial(
    () => Promise.resolve(outcome),
    () => 1000,
  );
  let state: TrialState | undefined;
  trial.subscribe((s) => (state = s));
  return {
    trial,
    state: () => {
      assert.ok(state);
      return state;
    },
  };
}

test('a trial ends with what the next feed tells of it, not with what the old one told', async () => {
  const t = trial({ kind: 'done' });
  assert.equal(await t.trial.begin('Garden', 'simulated', 'Home'), true);
  assert.deepEqual(t.state().trying, { wifi: 'Garden', from: 'Home', until: 1000 + TRIAL_MS });
  // The old feed goes on for a moment, and may tell that no earlier trial counts any more.
  const last = { ...HOME };
  t.trial.feed(true, last);
  t.trial.feed(false, last);
  t.trial.feed(true, last);
  assert.ok(t.state().trying, 'the next feed is open, and has told nothing yet');
  t.trial.feed(true, { ...HOME, trying: true });
  assert.ok(t.state().trying, 'it opened before the root knew itself on the new one');
  t.trial.feed(true, { ...HOME, wifi: 'Garden', tried: { wifi: 'Garden', outcome: 'kept' } });
  assert.deepEqual(t.state(), { asking: false, trying: null, error: null });
});

test('a root that restarted knows of no trial, and the page says so', async () => {
  const t = trial({ kind: 'done' });
  await t.trial.begin('Garden', 'simulated', 'Home');
  t.trial.feed(false, HOME);
  t.trial.feed(true, { ...HOME });
  assert.equal(t.state().trying, null);
  assert.match(t.state().error ?? '', /restarted.*“Home”/);
});

test('an ask refused or unanswered begins no trial', async () => {
  const refused = trial({ kind: 'refused', reason: 'same_wifi' });
  assert.equal(await refused.trial.begin('Home', 'simulated', 'Home'), false);
  assert.match(refused.state().error ?? '', /already/);
  const lost = trial({ kind: 'lost' });
  await lost.trial.begin('Garden', 'simulated', 'Home');
  assert.match(lost.state().error ?? '', /may be trying/);
});

test('a failed trial says why, and where the coordinator is', () => {
  for (const outcome of ['not_found', 'wrong_password', 'failed', 'no_address', 'not_reached']) {
    assert.match(triedWords({ wifi: 'Garden', outcome }, 'Home'), /“Garden”.*back on “Home”/);
  }
  assert.match(triedWords({ wifi: 'Home', outcome: 'wrong_password' }, 'Home'), /back on the old password/);
  assert.doesNotMatch(triedWords({ wifi: 'Garden', outcome: 'kept' }, 'Garden'), /back on/);
});
