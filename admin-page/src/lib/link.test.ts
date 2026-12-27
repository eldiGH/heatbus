import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { SessionState } from './api.ts';
import {
  ASK_MS,
  DOWN_MS,
  GOING_AWAY,
  type Handlers,
  Link,
  MAX_WAIT_MS,
  RESTART_MS,
  RESTART_WAIT_MS,
  SESSION_ENDED,
  SILENT_MS,
  type Socket,
  type Status,
  waitMs,
} from './link.ts';

/** A socket the test drives. */
class FakeSocket implements Socket {
  closed = false;
  readonly on: Handlers;
  constructor(on: Handlers) {
    this.on = on;
  }
  /** What the page sent on it. */
  asked: unknown[] = [];
  close(): void {
    this.closed = true;
  }
  send(data: string): void {
    this.asked.push(JSON.parse(data));
  }
  /** The root sends `message`. */
  tell(message: object): void {
    this.on.message(JSON.stringify(message));
  }
}

/** A world of fake time, sessions and sockets. */
class World {
  now = 0;
  sessions: SessionState[] = [];
  /** Where set, checks wait here until the test answers them, oldest first. */
  held: ((state: SessionState) => void)[] | null = null;
  sockets: FakeSocket[] = [];
  timers: { at: number; f: () => void; live: boolean }[] = [];
  link = new Link({
    session: () => {
      const held = this.held;
      if (held) return new Promise((resolve) => held.push(resolve));
      return Promise.resolve(this.sessions.shift() ?? { kind: 'unreachable' });
    },
    open: (handlers) => {
      const socket = new FakeSocket(handlers);
      this.sockets.push(socket);
      return socket;
    },
    now: () => this.now,
    after: (ms, f) => {
      const timer = { at: this.now + ms, f, live: true };
      this.timers.push(timer);
      return () => {
        timer.live = false;
      };
    },
  });

  /** Let time pass by `ms`, firing what falls due, and the promises they start. */
  async pass(ms: number): Promise<void> {
    const end = this.now + ms;
    for (;;) {
      await settle();
      const due = this.timers.filter((t) => t.live && t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      due.live = false;
      this.now = due.at;
      due.f();
    }
    this.now = end;
    await settle();
  }

  /** Answer the oldest check still waiting with `state`. */
  async answer(state: SessionState): Promise<void> {
    const resolve = this.held?.shift();
    assert.ok(resolve, 'a check is waiting');
    resolve(state);
    await settle();
  }

  /** The link's status: a call, so that an assertion on one does not narrow the next. */
  status(): Status {
    return this.link.view.status;
  }

  get socket(): FakeSocket {
    const socket = this.sockets.at(-1);
    assert.ok(socket, 'a socket was opened');
    return socket;
  }
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

const HELLO = { type: 'hello', firmware: [0, 111], protocol: [1, 1], login: '2026-12-20T10:00:00Z' };

test('the waits double up to their limit', () => {
  assert.equal(waitMs(0), 1000);
  assert.equal(waitMs(1), 2000);
  assert.equal(waitMs(4), 16_000);
  assert.equal(waitMs(5), MAX_WAIT_MS);
  assert.equal(waitMs(1000), MAX_WAIT_MS);
});

test('without a session the login is shown and no feed opened', async () => {
  const w = new World();
  w.sessions.push({ kind: 'none' });
  w.link.start();
  await w.pass(0);
  assert.equal(w.status().kind, 'login');
  assert.equal(w.sockets.length, 0);
});

test('with a session the feed opens and is live at its hello', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  assert.equal(w.status().kind, 'connecting');
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  assert.deepEqual(w.link.view.hello?.firmware, [0, 111]);
  w.now = 1234;
  w.socket.tell({ type: 'clock', utc: '2026-12-20T10:00:01Z', down: false });
  assert.deepEqual(w.link.view.clock, { utc: Date.parse('2026-12-20T10:00:01Z'), at: 1234 });
});

test('the house comes with the feed, is kept while it is lost, and goes at a logout', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.socket.tell({ type: 'device', path: 'root', stale: false, kind: 'coordinator', fw_version: '0.1', errors: [] });
  assert.deepEqual([...w.link.view.house.devices.keys()], ['root']);
  w.socket.on.close(1006);
  assert.equal(w.status().kind, 'lost');
  assert.equal(w.link.view.house.devices.size, 1, 'kept, dimmed');
  w.link.loggedOut();
  assert.equal(w.link.view.house.devices.size, 0);
});

test('a type it does not know is ignored, and so is garbage', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  const before = w.link.view;
  w.socket.tell({ type: 'zones', zones: [] });
  w.socket.on.message('not json');
  w.socket.on.message(new ArrayBuffer(2));
  assert.equal(w.link.view, before);
});

test('4001 ends the session: the login where none holds, and no retry', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' }, { kind: 'none' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.socket.on.close(SESSION_ENDED);
  assert.equal(w.status().kind, 'connecting');
  await w.pass(0);
  assert.equal(w.status().kind, 'login');
  assert.equal(w.link.view.hello, null);
  await w.pass(60_000);
  assert.equal(w.sockets.length, 1);
});

test('a password changed in this browser: 4001, and the feed opens again under the new cookie', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' }, { kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.socket.on.close(SESSION_ENDED);
  await w.pass(0);
  assert.equal(w.sockets.length, 2);
  assert.ok(w.link.view.hello, 'the page stays');
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
});

test('a password changed in this browser, its 4001 ahead of the answer: the page ends live, not at the login', async () => {
  for (const checked of ['before', 'after'] as const) {
    const w = new World();
    w.held = [];
    w.link.start();
    await w.answer({ kind: 'held' });
    w.socket.tell(HELLO);
    // The feed ends, and the session is asked for under the old cookie.
    w.socket.on.close(SESSION_ENDED);
    if (checked === 'before') await w.answer({ kind: 'none' });
    w.link.loggedIn();
    if (checked === 'after') await w.answer({ kind: 'none' });
    assert.equal(w.sockets.length, 2, checked);
    w.socket.tell(HELLO);
    assert.equal(w.status().kind, 'live', checked);
  }
});

test('a password changed with the old feed still open: it is closed, and its 4001 changes nothing', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  const old = w.socket;
  w.link.loggedIn();
  assert.ok(old.closed);
  assert.ok(w.link.view.hello, 'the page stays');
  old.on.close(SESSION_ENDED);
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  assert.equal(w.sockets.length, 2);
});

test('a root that restarts: what was shown stays, and the feed comes back', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.now = 10_000;
  w.socket.on.close(1006);
  assert.deepEqual(w.status(), { kind: 'lost', since: 10_000, retryAt: 11_000, restarting: false });
  assert.ok(w.link.view.hello, 'the last hello is kept');
  // Unreachable once, then the session holds again.
  w.sessions.push({ kind: 'unreachable' }, { kind: 'held' });
  await w.pass(1000);
  assert.deepEqual(w.status(), { kind: 'lost', since: 10_000, retryAt: 13_000, restarting: false });
  await w.pass(2000);
  assert.equal(w.sockets.length, 2);
  assert.equal(w.status().kind, 'lost', 'lost until the hello');
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  // The waits start again from the first.
  w.socket.on.close(1006);
  const status = w.status();
  assert.equal(status.kind === 'lost' && status.retryAt - w.now, 1000);
});

test('a silent feed is taken as dead and closed', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  for (let i = 0; i < 10; i++) {
    await w.pass(1000);
    w.socket.tell({ type: 'clock', utc: null, down: false });
  }
  assert.equal(w.status().kind, 'live', 'a clock each second keeps it');
  const first = w.socket;
  await w.pass(SILENT_MS);
  assert.ok(first.closed);
  assert.equal(w.status().kind, 'lost');
  // A close that comes late from the dead socket changes nothing.
  first.on.close(SESSION_ENDED);
  assert.equal(w.status().kind, 'lost');
});

test('a root that cannot take a session yet says why, and is asked again', async () => {
  const w = new World();
  w.sessions.push({ kind: 'unavailable', reason: 'the clock is not set' }, { kind: 'none' });
  w.link.start();
  await w.pass(0);
  assert.deepEqual(w.status(), { kind: 'unavailable', reason: 'the clock is not set', retryAt: 1000 });
  await w.pass(1000);
  assert.equal(w.status().kind, 'login');
});

test('a root expected back at any moment is asked for often', async () => {
  const w = new World();
  w.link.waitAtMost(3000);
  w.link.start();
  await w.pass(60_000);
  const status = w.status();
  assert.ok(status.kind === 'lost' && status.retryAt - w.now <= 3000);
  w.link.waitAtMost(MAX_WAIT_MS);
  await w.pass(3000);
  const later = w.status();
  assert.ok(later.kind === 'lost' && later.retryAt - w.now > 20_000, 'and as before once it is not');
});

test('retry now asks at once, and only once', async () => {
  const w = new World();
  w.link.start();
  await w.pass(0);
  assert.equal(w.status().kind, 'lost');
  w.sessions.push({ kind: 'held' });
  w.link.retryNow();
  await w.pass(0);
  assert.equal(w.sockets.length, 1);
  await w.pass(1000);
  assert.equal(w.sockets.length, 1, 'the cancelled retry did not fire');
});

test('logging out closes the feed', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.link.loggedOut();
  assert.ok(w.socket.closed);
  assert.equal(w.status().kind, 'login');
  await w.pass(60_000);
  assert.equal(w.status().kind, 'login', 'the silence timer was cancelled');
});

test('a request apart from the feed has its connection, and the feed comes back where the page stays', async () => {
  const w = new World();
  w.sessions = [{ kind: 'held' }];
  w.link.start();
  await w.pass(0);
  w.sockets[0]?.tell(HELLO);
  // Refused: the feed again, under the session that still holds.
  const refused = await w.link.apart(
    () => {
      assert.equal(w.sockets[0]?.closed, true, 'its connection is free before the request goes');
      return Promise.resolve('refused');
    },
    (result) => result === 'refused',
  );
  assert.equal(refused, 'refused');
  assert.equal(w.sockets.length, 2);
  w.sockets[1]?.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  // Done: the caller goes on, to the login or under a new cookie.
  await w.link.apart(
    () => Promise.resolve('done'),
    (result) => result === 'refused',
  );
  assert.equal(w.sockets.length, 2);
  w.link.loggedOut();
  await w.pass(MAX_WAIT_MS);
  assert.deepEqual([w.status().kind, w.sockets.length], ['login', 2]);
});

test('a retry asked for while a check waits starts no second chain of checks', async () => {
  const w = new World();
  w.held = [];
  w.link.start();
  await w.answer({ kind: 'unreachable' });
  await w.pass(1000);
  assert.equal(w.held.length, 1, 'the retry’s check waits');
  w.link.retryNow();
  w.link.retryNow();
  assert.equal(w.held.length, 1, 'no check is started while one waits');
  await w.answer({ kind: 'unreachable' });
  // The root comes back: every later check finds the session.
  w.held = null;
  w.sessions = Array.from({ length: 10 }, () => ({ kind: 'held' }));
  await w.pass(2000);
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  for (let i = 0; i < 40; i++) {
    await w.pass(1000);
    w.socket.tell({ type: 'clock', utc: null, down: false });
  }
  assert.equal(w.sockets.length, 1, 'no stray check reopened the feed');
  assert.equal(w.status().kind, 'live');
});

test('a check answered after a logout or a login changes nothing', async () => {
  const w = new World();
  w.held = [];
  w.link.start();
  await w.answer({ kind: 'unreachable' });
  await w.pass(1000);
  w.link.loggedOut();
  await w.answer({ kind: 'held' });
  assert.equal(w.status().kind, 'login', 'the logout stands');
  assert.equal(w.sockets.length, 0);

  w.link.start();
  w.link.loggedIn();
  await w.answer({ kind: 'none' });
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live', 'the login stands');

  // Lost again: a retry asked for starts a check, the superseded ones forgotten.
  w.socket.on.close(1006);
  w.link.retryNow();
  assert.equal(w.held.length, 1, 'a check starts');
});

/** A world whose feed is live. */
async function live(): Promise<World> {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  return w;
}

test('an ask goes up the feed under a number, and its result ends it', async () => {
  const w = await live();
  const first = w.link.ask({ type: 'setpoint', zone: 3, value: 21.5 });
  const second = w.link.ask({ type: 'end_hold', zone: 3 });
  assert.deepEqual(w.socket.asked, [
    { type: 'setpoint', zone: 3, value: 21.5, id: 1 },
    { type: 'end_hold', zone: 3, id: 2 },
  ]);
  w.socket.tell({ type: 'result', id: 2, error: 'no_unit' });
  w.socket.tell({ type: 'result', id: 1, error: null });
  assert.deepEqual(await first, { kind: 'done' });
  assert.deepEqual(await second, { kind: 'refused', reason: 'no_unit' });
  w.socket.tell({ type: 'result', id: 1, error: null });
  assert.equal(w.status().kind, 'live', 'a result nobody waits for changes nothing');
  const week = w.link.ask({ type: 'read_week', zone: 3 });
  w.socket.tell({ type: 'result', id: 3, error: null, cells: '0101', levels: [21, null] });
  assert.deepEqual(await week, { kind: 'done', cells: '0101', levels: [21, null] });
});

test('an ask with no result is lost: after its wait, when the feed ends, or with no feed', async () => {
  const w = await live();
  const silent = w.link.ask({ type: 'mode', zone: 0, mode: 'manual' });
  // The root goes on sending its clock, so the feed itself is not taken as dead.
  for (let ms = 0; ms < ASK_MS; ms += 1000) {
    await w.pass(1000);
    w.socket.tell({ type: 'clock', utc: null, down: false });
  }
  assert.deepEqual(await silent, { kind: 'lost' });
  const cut = w.link.ask({ type: 'mode', zone: 0, mode: 'auto' });
  w.socket.on.close(1006);
  assert.deepEqual(await cut, { kind: 'lost' });
  assert.equal(w.status().kind, 'lost');
  const sockets = w.sockets.length;
  assert.deepEqual(await w.link.ask({ type: 'end_hold', zone: 0 }), { kind: 'lost' });
  assert.equal(w.sockets.length, sockets);
  assert.equal(w.socket.asked.length, 2, 'nothing was sent');
});

test('what was set is at the bottom of the tree once a clock says that nothing is on its way', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  assert.equal(await w.link.reached(), false, 'no feed');
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  const ends: boolean[] = [];
  const wait = () => void w.link.reached().then((there) => ends.push(there));
  const clock = async (down: boolean) => {
    w.socket.tell({ type: 'clock', utc: null, down });
    await w.pass(1000);
  };
  wait();
  await clock(true);
  assert.deepEqual(ends, []);
  await clock(false);
  assert.deepEqual(ends, [true]);
  wait();
  for (let ms = 0; ms < DOWN_MS; ms += 1000) await clock(true);
  assert.deepEqual(ends, [true, false], 'not for ever');
  wait();
  w.socket.on.close(1006);
  await w.pass(0);
  assert.deepEqual(ends, [true, false, false], 'the feed ended first');
});

test('a root that says it restarts is not lost: tried often, and lost only where it stays away', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  w.socket.on.close(GOING_AWAY);
  const restarting = () => {
    const status = w.status();
    assert.equal(status.kind, 'lost');
    return status.restarting;
  };
  assert.equal(restarting(), true);
  await w.pass(30_000);
  const status = w.status();
  assert.ok(status.kind === 'lost' && status.retryAt - w.now <= RESTART_WAIT_MS);
  w.sessions.push({ kind: 'unavailable', reason: 'the clock is not set' });
  await w.pass(RESTART_WAIT_MS);
  assert.equal(restarting(), true, 'it answers, but is not ready');
  // Back, and then gone without a word.
  w.sessions.push({ kind: 'held' });
  await w.pass(RESTART_WAIT_MS);
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
  w.socket.on.close(1006);
  assert.equal(restarting(), false);
  w.sessions.push({ kind: 'held' });
  await w.pass(1000);
  w.socket.tell(HELLO);
  w.socket.on.close(GOING_AWAY);
  await w.pass(RESTART_MS + RESTART_WAIT_MS);
  assert.equal(restarting(), false, 'it did not come back');
});

test('a page being left closes its feed and tries nothing more, until it is shown again', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  const left = w.socket;
  w.link.stop();
  assert.equal(left.closed, true);
  await w.pass(60_000);
  assert.equal(w.socket, left, 'no other was opened');
  assert.equal(w.status().kind, 'live', 'nothing said of it on the way out');
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  assert.notEqual(w.socket, left);
});

test('a page nobody looks at closes its feed, is no longer live, and is again once shown', async () => {
  const w = new World();
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  w.socket.tell(HELLO);
  const left = w.socket;
  w.link.pause();
  assert.equal(left.closed, true);
  assert.equal(w.status().kind, 'connecting');
  assert.ok(w.link.view.hello, 'what was shown stays');
  await w.pass(600_000);
  assert.equal(w.socket, left, 'nothing is tried meanwhile');
  w.sessions.push({ kind: 'held' });
  w.link.start();
  await w.pass(0);
  assert.notEqual(w.socket, left);
  w.socket.tell(HELLO);
  assert.equal(w.status().kind, 'live');
});

test('a page paused while the root is lost asks nothing until it is shown', async () => {
  const w = new World();
  w.link.start();
  await w.pass(0);
  assert.equal(w.status().kind, 'lost');
  w.link.pause();
  w.sessions.push({ kind: 'held' });
  await w.pass(600_000);
  assert.equal(w.sockets.length, 0);
  assert.equal(w.status().kind, 'lost');
  w.link.start();
  await w.pass(0);
  assert.equal(w.sockets.length, 1);
});
