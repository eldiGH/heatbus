import assert from 'node:assert/strict';
import { test } from 'node:test';

import { NAVIGATION_MS, navigated } from './offline.ts';

const ICON = '<svg id="mark"></svg>';

/** A navigation whose load is `load`; `late` lets the time limit pass, `waiting` whether it still runs. */
function navigation(load: (signal: AbortSignal) => Promise<Response>) {
  let timer: (() => void) | null = null;
  const answer = navigated(
    {
      load,
      after: (ms, f) => {
        assert.equal(ms, NAVIGATION_MS);
        timer = f;
        return () => {
          timer = null;
        };
      },
    },
    ICON,
  );
  return { answer, late: () => timer?.(), waiting: () => timer !== null };
}

/** A load that nothing answers until it is given up. */
const held = (signal: AbortSignal) =>
  new Promise<Response>((_, reject) => {
    signal.addEventListener('abort', () => {
      reject(new Error('aborted'));
    });
  });

test("the network's answer passes as it is, the root's own busy page too", async () => {
  for (const status of [200, 404, 503]) {
    const response = new Response('the root', { status });
    const { answer, waiting } = navigation(() => Promise.resolve(response));
    assert.equal(await answer, response);
    assert.equal(waiting(), false, 'the body has no limit');
  }
});

test('with no network the offline page says that the heating cannot be reached', async () => {
  const { answer } = navigation(() => Promise.reject(new TypeError('Failed to fetch')));
  const response = await answer;
  assert.equal(response.status, 503);
  assert.equal(response.headers.get('Cache-Control'), 'no-store');
  assert.match(response.headers.get('Content-Security-Policy') ?? '', /default-src 'none'/);
  const page = await response.text();
  assert.match(page, /The heating cannot be reached/);
  assert.match(page, /setTimeout\(retry, 10000\)/, 'it tries again by itself');
  assert.match(
    page,
    /if \(document\.hidden\) document\.addEventListener\('visibilitychange', again\)/,
    'once looked at',
  );
  assert.doesNotMatch(page, /http-equiv="refresh"/, 'which loads nothing at an address with a fragment');
  assert.ok(page.includes(ICON));
  assert.doesNotMatch(page, /src=|<link/, 'nothing from the network');
});

test('a proxy that speaks for a root that is down is not shown', async () => {
  for (const status of [502, 504]) {
    const { answer } = navigation(() => Promise.resolve(new Response('', { status })));
    assert.match(await (await answer).text(), /root coordinator does not answer/);
  }
});

test('a navigation that nothing answers is given up after its time', async () => {
  const { answer, late } = navigation(held);
  late();
  assert.match(await (await answer).text(), /root coordinator does not answer/);
});
