import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';

import { BUSY, changePassword, checkRelease, logout, pageServed, reason, sendRelease, session } from './api.ts';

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
  assert.equal(await reason(busy), BUSY);
  assert.equal(await reason(new Response('', { status: 502, statusText: 'Bad Gateway' })), '502 Bad Gateway');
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

test('a change of the password: wrong, waiting and an ended session told apart', async () => {
  const asked = answer(() => new Response(null, { status: 204 }));
  assert.deepEqual(await changePassword('old & grey', 'zażółć+1'), { kind: 'ok' });
  assert.equal(asked[0]?.body, 'password=old+%26+grey&new=za%C5%BC%C3%B3%C5%82%C4%87%2B1');
  answer(() => plain(422, 'that is not the current password'));
  assert.deepEqual(await changePassword('a', 'b'), { kind: 'wrong' });
  answer(() => plain(401, 'not logged in'));
  assert.deepEqual(await changePassword('a', 'b'), { kind: 'ended' });
  answer(() => new Response('', { status: 429, headers: { 'Retry-After': '30' } }));
  assert.deepEqual(await changePassword('a', 'b'), { kind: 'wait', seconds: 30 });
  answer(() => plain(400, 'a password has 8 to 64 bytes'));
  assert.deepEqual(await changePassword('a', 'b'), { kind: 'refused', reason: 'a password has 8 to 64 bytes' });
  answer(() => Promise.reject(new TypeError('network')));
  assert.deepEqual(await changePassword('a', 'b'), { kind: 'unreachable' });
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

// Bench, 22.12.2026: a page renewed beside another ended on the browser's error page. Its look at the root's page left
// the answer unread, so the reload needed a connection more, and two for its files, where the root has two in all.
test('a page about to load itself again has read the new one, and holds its files', async () => {
  const html =
    '<link rel="stylesheet" href="/assets/index-b.css"><script type="module" src="/assets/index-b.js"></script>' +
    '<link rel="manifest" href="manifest.webmanifest">';
  const asked: [string, RequestCache | undefined][] = [];
  const answers: Response[] = [];
  let refused = '';
  globalThis.fetch = (input, init) => {
    const path = input as string;
    asked.push([path, init?.cache]);
    const made = path === refused ? plain(503, 'busy') : new Response(path === '/' ? html : 'body');
    answers.push(made);
    return Promise.resolve(made);
  };
  assert.equal(await pageServed(), true);
  assert.deepEqual(asked, [
    ['/', 'no-store'],
    ['/assets/index-b.css', 'default'],
    ['/assets/index-b.js', 'default'],
  ]);
  assert.ok(answers.every((made) => made.bodyUsed));
  refused = '/assets/index-b.js';
  assert.equal(await pageServed(), false, 'the reload would stand there without it');
  refused = '/';
  assert.equal(await pageServed(), false);
});
