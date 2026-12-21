import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Outcome } from './control.ts';
import type { Network } from './messages.ts';
import { type Nearby, Search, type SearchState, bars, shifts, signalWords } from './nearby.ts';

function network(scans: number): Network {
  return {
    type: 'network',
    wifi: 'Home',
    open: false,
    state: 'online',
    address: null,
    ntp: null,
    ntp_source: 'none',
    ntp_address: null,
    scans,
    trying: false,
    tried: null,
  };
}

const AROUND: Nearby[] = ['a', 'b', 'c'].map((ssid, i) => ({ ssid, rssi: -50 - i, open: false }));

/** A root that hears `AROUND`, two a page. */
class Root {
  asked: string[] = [];
  outcome: Outcome = { kind: 'done' };
  around = AROUND;
  late: (() => void) | null = null;
  state: SearchState = { searching: false, found: null, error: null };
  search = new Search({
    ask: (command) => {
      this.asked.push(command.type === 'wifi_scan' ? 'scan' : String(command.place));
      if (command.type === 'wifi_scan' || this.outcome.kind !== 'done') return Promise.resolve(this.outcome);
      return Promise.resolve({ kind: 'done', networks: this.around.slice(command.place, command.place + 2) });
    },
    after: (_, f) => {
      this.late = f;
      return () => {
        this.late = null;
      };
    },
  });
  constructor() {
    this.search.subscribe((s) => (this.state = s));
    this.search.feed(network(4));
  }
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test('a search that ended is read to its end', async () => {
  const r = new Root();
  await r.search.start();
  assert.equal(r.state.searching, true);
  r.search.feed(network(4));
  assert.deepEqual(r.asked, ['scan'], 'told again, but not of a search');
  r.search.feed(network(5));
  await settle();
  assert.deepEqual(r.asked, ['scan', '0', '2', '3']);
  assert.deepEqual(r.state, { searching: false, found: AROUND, error: null });
  assert.equal(r.late, null);
});

test('another page’s search is not read unasked', async () => {
  const r = new Root();
  r.search.feed(network(5));
  await settle();
  assert.deepEqual(r.asked, []);
});

test('a name read twice, as another page’s search ended between two pages, is listed once', async () => {
  const r = new Root();
  await r.search.start();
  r.search.feed(network(5));
  // The second page is of the other search, where `b` fell behind `a` and a new one.
  r.around = ['x', 'a', 'b', 'c'].map((ssid) => ({ ssid, rssi: -60, open: false }));
  await settle();
  assert.deepEqual(
    r.state.found?.map(({ ssid }) => ssid),
    ['a', 'b', 'c'],
  );
});

test('a search refused, or that never ends, is said', async () => {
  const r = new Root();
  r.outcome = { kind: 'lost' };
  await r.search.start();
  assert.match(r.state.error ?? '', /No answer/);
  r.outcome = { kind: 'done' };
  await r.search.start();
  r.late?.();
  assert.deepEqual([r.state.searching, r.state.error], [false, 'The search did not end.']);
});

test('a view that went hears no more of its search', async () => {
  const r = new Root();
  await r.search.start();
  r.search.feed(network(5));
  r.search.drop();
  await settle();
  assert.deepEqual([r.state.searching, r.state.found], [false, null]);
});

test('only networks in both lists that changed places shift', () => {
  const list = (names: string) => names.split(' ').map((ssid) => ({ ssid, rssi: -50, open: false }));
  const height = (ssid: string) => (ssid === 'b' ? 60 : 40);
  const of = (before: string, now: string) => [...shifts(list(before), list(now), height)];
  assert.deepEqual(of('x', 'a b c'), [], 'all new');
  assert.deepEqual(of('a c', 'a b c'), [], 'one grows in between');
  assert.deepEqual(of('a b c', 'c'), [], 'two gone');
  assert.deepEqual(of('a b c', 'x b a c'), [
    ['b', 40],
    ['a', -60],
  ]);
});

test('a signal in bars and words', () => {
  assert.deepEqual([-40, -55, -61, -78, -90].map(bars), [4, 4, 3, 2, 1]);
  assert.equal(signalWords(-90), 'Very weak');
});
