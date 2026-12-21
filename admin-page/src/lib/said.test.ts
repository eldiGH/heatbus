import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Arrival, SAID_MS, type Sign, Signs } from './said.ts';

/** The signs of one form, whose arrivals and time the test drives. */
function bench(arrives = true) {
  const arrivals: ((arrival: Arrival) => void)[] = [];
  const timers: { ms: number; f: () => void }[] = [];
  const shown: Sign[] = [];
  const after = (ms: number, f: () => void) => {
    const timer = { ms, f };
    timers.push(timer);
    return () => void timers.splice(timers.indexOf(timer), 1);
  };
  const arrive = () => new Promise<Arrival>((resolve) => arrivals.push(resolve));
  const signs = new Signs({ after, arrive: arrives ? arrive : undefined }, (sign) => shown.push(sign));
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  return { signs, arrivals, timers, shown, settle };
}

test('what is saved on the root is said for a while', () => {
  const b = bench(false);
  void b.signs.taken();
  assert.deepEqual(b.shown, [{ kind: 'there' }]);
  assert.equal(b.timers[0]?.ms, SAID_MS);
  b.timers[0].f();
  assert.deepEqual(b.shown.at(-1), null);
});

test('what goes on to the devices is on its way until it is there', async () => {
  const b = bench();
  void b.signs.taken();
  assert.deepEqual(b.shown, [{ kind: 'way' }]);
  b.arrivals[0]?.({ kind: 'there' });
  await b.settle();
  assert.deepEqual(b.shown.at(-1), { kind: 'there' });
  assert.equal(b.timers.length, 1);
});

test('what waits for a silent device stays said until the next change', async () => {
  const b = bench();
  const waits: Arrival = { kind: 'waits', why: 'Bedroom does not answer.' };
  void b.signs.taken();
  b.arrivals[0]?.(waits);
  await b.settle();
  assert.deepEqual([b.shown.at(-1), b.timers.length], [waits, 0]);
  b.signs.clear();
  assert.equal(b.shown.at(-1), null);
});

test('what waited for a silent device is there once the device is back and has it', async () => {
  const arrivals: Arrival[] = [{ kind: 'waits', why: 'Bedroom does not answer.' }, { kind: 'there' }];
  let back: () => void = () => undefined;
  const shown: Sign[] = [];
  const signs = new Signs(
    {
      after: () => () => undefined,
      arrive: () => Promise.resolve(arrivals.shift() ?? { kind: 'there' }),
      back: () => new Promise((resolve) => (back = resolve)),
    },
    (sign) => shown.push(sign),
  );
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  void signs.taken();
  await settle();
  assert.equal(shown.at(-1)?.kind, 'waits');
  back();
  await settle();
  assert.deepEqual(shown.at(-1), { kind: 'there' });
});

test('an arrival of what was changed since says nothing', async () => {
  const b = bench();
  void b.signs.taken();
  b.signs.clear();
  void b.signs.taken();
  b.arrivals[0]?.({ kind: 'there' });
  await b.settle();
  assert.deepEqual(b.shown.at(-1), { kind: 'way' }, 'the second is on its way');
});
