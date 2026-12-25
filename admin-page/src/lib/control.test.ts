import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  Act,
  type ActState,
  type Outcome,
  REST_MS,
  SEEN_MS,
  type Seen,
  Wish,
  type WishState,
  encode,
  outcomeWords,
  SHARE_STEP,
  stepped,
  typed,
  wishSign,
} from './control.ts';
import { SAID_MS } from './said.ts';

test('a command is one flat object the root reads, its value in tenths', () => {
  assert.deepEqual(JSON.parse(encode(7, { type: 'setpoint', zone: 3, value: 21.5 })), {
    type: 'setpoint',
    zone: 3,
    value: 21.5,
    id: 7,
  });
  assert.equal(
    encode(8, { type: 'hold', zone: 0, value: 0.1 + 0.2, minutes: 120 }),
    '{"type":"hold","zone":0,"value":0.3,"minutes":120,"id":8}',
  );
  assert.equal(encode(9, { type: 'end_hold', zone: 2 }), '{"type":"end_hold","zone":2,"id":9}');
  assert.equal(
    encode(10, { type: 'mode', zone: 2, mode: 'manual' }),
    '{"type":"mode","zone":2,"mode":"manual","id":10}',
  );
  assert.equal(encode(11, { type: 'read_week', zone: 4 }), '{"type":"read_week","zone":4,"id":11}');
  assert.equal(encode(12, { type: 'week', zone: 4, cells: 'vr6+' }), '{"type":"week","zone":4,"cells":"vr6+","id":12}');
});

test('a step lands on the half degree and stays within the limits', () => {
  assert.equal(stepped(21, 1, 5, 30), 21.5);
  assert.equal(stepped(32, -1, 0, 100, SHARE_STEP), 30);
  assert.equal(stepped(100, 1, 0, 100, SHARE_STEP), 100);
  assert.equal(stepped(21, -1, 5, 30), 20.5);
  assert.equal(stepped(21.3, 1, 5, 30), 21.5);
  assert.equal(stepped(21.3, -1, 5, 30), 21);
  assert.equal(stepped(29.8, 1, 5, 30), 30);
  assert.equal(stepped(30, 1, 5, 30), 30);
  assert.equal(stepped(18, -1, 18, 24), 18);
  assert.equal(stepped(16, 1, 18, 24), 18);
});

test('a value typed by hand is a number within the limits, to a tenth', () => {
  assert.equal(typed('21', 5, 30), 21);
  assert.equal(typed(' 21,5 ', 5, 30), 21.5);
  assert.equal(typed('21.26', 5, 30), 21.3);
  assert.equal(typed('21.', 5, 30), 21);
  assert.equal(typed('21.5°', 5, 30), 21.5);
  assert.equal(typed('30', 5, 30), 30);
  for (const text of ['', '4.9', '30.1', 'warm', '-20', '2e1', '21.5.5']) assert.equal(typed(text, 5, 30), null);
});

test('why an ask was not done is said in words', () => {
  assert.match(outcomeWords({ kind: 'lost' }), /No answer/);
  assert.match(outcomeWords({ kind: 'refused', reason: 'no_unit' }), /no unit/);
  assert.equal(outcomeWords({ kind: 'refused', reason: 'something_new' }), 'Refused: something new.');
});

/** A wish with fake time and a root the test answers for. */
class World {
  now = 0;
  sent: number[] = [];
  /** What the root answers; a test sets `hold` to answer by hand. */
  outcome: Outcome = { kind: 'done' };
  hold: ((outcome: Outcome) => void)[] | null = null;
  timers: { at: number; f: () => void; live: boolean }[] = [];
  state: WishState<number> = { wanted: null, error: null, came: false };
  wish = new Wish<number>({
    send: (value) => {
      this.sent.push(value);
      const hold = this.hold;
      return hold ? new Promise((resolve) => hold.push(resolve)) : Promise.resolve(this.outcome);
    },
    after: (ms, f) => {
      const timer = { at: this.now + ms, f, live: true };
      this.timers.push(timer);
      return () => {
        timer.live = false;
      };
    },
  });

  constructor() {
    this.wish.subscribe((state) => (this.state = state));
  }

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
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

test('a hand stepping through values sends only the last, once it rests', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS - 1);
  w.wish.set(22);
  await w.pass(REST_MS - 1);
  assert.deepEqual(w.sent, []);
  assert.deepEqual(w.state, { wanted: 22, error: null, came: false });
  await w.pass(1);
  assert.deepEqual(w.sent, [22]);
  assert.equal(w.state.wanted, 22, 'shown until the feed has it');
  w.wish.actual(22);
  assert.deepEqual(w.state, { wanted: null, error: null, came: true });
});

test('a value stepped back to where it was is not sent', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  w.wish.set(21);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, []);
  assert.deepEqual(w.state, { wanted: null, error: null, came: false });
});

test('the feed passing through the wanted value before it was sent does not end the wish', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  w.wish.actual(22);
  assert.equal(w.state.wanted, 22);
  w.wish.actual(21);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [22]);
});

test('a refusal ends the wish and says why, until the next', async () => {
  const w = new World();
  w.outcome = { kind: 'refused', reason: 'no_unit' };
  w.wish.actual(21);
  w.wish.set(22);
  await w.pass(REST_MS);
  assert.equal(w.state.wanted, null);
  assert.match(w.state.error ?? '', /no unit/);
  w.outcome = { kind: 'done' };
  w.wish.set(22.5);
  assert.deepEqual(w.state, { wanted: 22.5, error: null, came: false });
});

test('a wish the room never shows gives up and says so', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  await w.pass(REST_MS + SEEN_MS - 1);
  assert.equal(w.state.wanted, 22);
  await w.pass(1);
  assert.equal(w.state.wanted, null);
  assert.match(w.state.error ?? '', /not seen/);
});

test('an answer to a wish since changed counts for nothing', async () => {
  const w = new World();
  w.hold = [];
  w.wish.actual(21);
  w.wish.set(22);
  await w.pass(REST_MS);
  w.wish.set(23);
  w.hold.shift()?.({ kind: 'refused', reason: 'no_unit' });
  await w.pass(0);
  assert.deepEqual(w.state, { wanted: 23, error: null, came: false });
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [22, 23]);
});

test('a dropped wish sends nothing', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  w.wish.drop();
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, []);
  assert.equal(w.state.wanted, null);
});

test('a step back while the first is taken but not yet seen is sent', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  w.wish.set(21);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [21.5, 21], 'the root holds 21.5, whatever the feed still says');
  w.wish.actual(21.5);
  assert.equal(w.state.wanted, 21, 'the first value passing by does not end the second wish');
  w.wish.actual(21);
  assert.deepEqual(w.state, { wanted: null, error: null, came: true });
});

test('a step back to a value the root is still answering for is sent', async () => {
  const w = new World();
  w.hold = [];
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  w.wish.set(21);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [21.5, 21]);
});

test('a value asked for again while it waits to be seen is not sent twice', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  w.wish.set(22);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [21.5]);
  assert.equal(w.state.wanted, 21.5, 'still waiting to be seen');
  w.wish.actual(21.5);
  assert.equal(w.state.wanted, null);
});

test('after an ask with no answer the next is always sent', async () => {
  const w = new World();
  w.outcome = { kind: 'lost' };
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  assert.match(w.state.error ?? '', /may not be set/);
  w.outcome = { kind: 'done' };
  w.wish.set(21);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [21.5, 21], 'the root may hold 21.5');
});

test('a wish flushed is sent at once, and one already sent is not sent again', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  w.wish.flush();
  assert.deepEqual(w.sent, [22]);
  await w.pass(REST_MS + SEEN_MS);
  assert.deepEqual(w.sent, [22]);
  assert.deepEqual(w.state, { wanted: null, error: null, came: false }, 'nobody is left to tell');
  w.wish.set(23);
  await w.pass(REST_MS);
  w.wish.flush();
  assert.deepEqual(w.sent, [22, 23]);
});

test('a value asked for by other means is waited for, and a pending wish not sent behind it', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  w.wish.asked(22);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, []);
  assert.equal(w.state.wanted, 22);
  w.wish.actual(22);
  assert.equal(w.state.wanted, null);
});

test('a wish back at the value the feed last told ends quietly where the feed says nothing new', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  w.wish.set(21);
  await w.pass(REST_MS + SEEN_MS);
  assert.deepEqual(w.sent, [21.5, 21]);
  assert.deepEqual(w.state, { wanted: null, error: null, came: true });
});

test('after a wish dropped, as where its hold was refused, the same value is sent when next chosen', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.asked(22);
  w.wish.drop();
  w.wish.set(22);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [22], 'the root may not hold 22');
});

test('the feed repeating its old value is no word on what was asked since', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(21.5);
  await w.pass(REST_MS);
  w.wish.set(21);
  await w.pass(REST_MS);
  // The zone's message comes again with the temperature, its setpoint still the old 21.
  w.wish.actual(21);
  assert.equal(w.state.wanted, 21, 'not confirmed by a value older than the ask');
  w.wish.set(21.5);
  await w.pass(REST_MS);
  assert.deepEqual(w.sent, [21.5, 21, 21.5], 'the root holds 21, so 21.5 is asked for again');
});

test('a wish that came true is said for a while, and no longer once the next is made', async () => {
  const w = new World();
  w.wish.actual(21);
  w.wish.set(22);
  assert.deepEqual(wishSign(w.state), { kind: 'way' });
  await w.pass(REST_MS);
  w.wish.actual(22);
  assert.deepEqual(wishSign(w.state), { kind: 'there' });
  await w.pass(SAID_MS);
  assert.equal(wishSign(w.state), null);
  w.wish.set(23);
  await w.pass(REST_MS);
  w.wish.actual(23);
  w.wish.set(24);
  assert.deepEqual(wishSign(w.state), { kind: 'way' });
  await w.pass(REST_MS);
  w.wish.actual(24);
  await w.pass(SAID_MS - 1);
  assert.deepEqual(wishSign(w.state), { kind: 'there' }, 'its own while, not the one before’s');
});

test('an act is under way until the feed shows it, and one at a time', async () => {
  const timers: { ms: number; f: () => void; live: boolean }[] = [];
  const act = new Act<string>((ms, f) => {
    const timer = { ms, f, live: true };
    timers.push(timer);
    return () => {
      timer.live = false;
    };
  });
  const states: ActState<string>[] = [];
  act.subscribe((state) => states.push(state));
  const state = () => states.at(-1);
  let seen: Seen = 'no';
  const done = () => Promise.resolve<Outcome>({ kind: 'done' });
  const look = () => seen;
  assert.equal(await act.do('hold', done, look), true);
  assert.equal(await act.do('end', done, look), false, 'the first is under way');
  act.told();
  assert.deepEqual(state(), { busy: 'hold', error: null });
  seen = 'yes';
  act.told();
  assert.deepEqual(state(), { busy: null, error: null });
  assert.equal(timers[0]?.live, false);
  // Not seen in time: said, but for one that may have been.
  for (const [last, error] of [
    ['no', 'Taken by the root, but not seen yet.'],
    ['maybe', null],
  ] as const) {
    seen = last;
    await act.do('hold', done, look);
    assert.equal(timers.at(-1)?.ms, SEEN_MS);
    timers.at(-1)?.f();
    assert.deepEqual(state(), { busy: null, error });
  }
  assert.equal(await act.do('hold', () => Promise.resolve({ kind: 'refused', reason: 'no_unit' }), look), false);
  assert.match(state()?.error ?? '', /no unit/);
});
