import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';

import { checkRelease, logout, reason, sendRelease, session } from './api.ts';

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

/** Answer every request with `make()`, keeping what was asked. */
function answer(make: () => Response | Promise<Response>): RequestInit[] {
  const asked: RequestInit[] = [];
  globalThis.fetch = (_input, init) => {
    asked.push(init ?? {});
    return Promise.resolve(make());
  };
  return asked;
}

const plain = (status: number, text: string): Response =>
  new Response(text, { status, headers: { 'Content-Type': 'text/plain; charset=utf-8' } });

test('a refusal’s plain text is its reason; the busy page’s HTML is not', async () => {
  assert.equal(await reason(plain(503, 'the clock is not set yet')), 'the clock is not set yet');
  const busy = new Response('<!doctype html><title>busy</title>', {
    status: 503,
    statusText: 'Service Unavailable',
    headers: { 'Content-Type': 'text/html; charset=utf-8' },
  });
  assert.equal(await reason(busy), '503 Service Unavailable');
});

test('every request has a time limit', async () => {
  const asked = answer(() => new Response(null, { status: 204 }));
  assert.deepEqual(await session(), { kind: 'held' });
  assert.ok(asked[0]?.signal instanceof AbortSignal);
});

test('a release’s answer is taken, the root’s own reason, or a broken connection', async () => {
  const asked = answer(() => new Response(null, { status: 204 }));
  assert.deepEqual(await checkRelease('head'), { kind: 'taken' });
  assert.equal(asked[0]?.body, 'head');
  answer(() => plain(422, 'the release arrived damaged'));
  const stop = new AbortController();
  const damaged = { kind: 'refused', reason: 'the release arrived damaged' };
  assert.deepEqual(await sendRelease(new Blob(['x']), stop.signal), damaged);
  const sent = answer(() => Promise.reject(new TypeError('network')));
  assert.deepEqual(await sendRelease(new Blob(['x']), stop.signal), { kind: 'broken' });
  stop.abort();
  assert.ok(sent[0]?.signal?.aborted, 'the user’s stop breaks it off');
});

test('a logout that did not happen says so', async () => {
  answer(() => new Response(null, { status: 204 }));
  assert.deepEqual(await logout(true), { kind: 'done' });
  answer(() => plain(401, 'not logged in'));
  assert.deepEqual(await logout(true), { kind: 'done' }, 'no session held anyway');
  answer(() => plain(403, 'from another site'));
  assert.deepEqual(await logout(true), { kind: 'failed', reason: 'from another site' });
  answer(() => Promise.reject(new TypeError('network')));
  assert.deepEqual(await logout(false), { kind: 'failed', reason: 'The coordinator does not answer.' });
});
