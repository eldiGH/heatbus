import assert from 'node:assert/strict';
import { test } from 'node:test';

import { STYLE_TRIES, styled } from './style.ts';

/** How often a stylesheet that comes at the ask `comes` is asked for; 0 for one that is there. */
async function asks(comes: number): Promise<number> {
  let asked = 0;
  await styled({
    there: () => comes === 0,
    again: () => {
      asked += 1;
      return Promise.resolve(asked === comes);
    },
    wait: () => Promise.resolve(),
  });
  return asked;
}

test('a stylesheet that did not come is asked for until it does, and not for ever', async () => {
  assert.equal(await asks(0), 0);
  assert.equal(await asks(1), 1);
  assert.equal(await asks(3), 3);
  assert.equal(await asks(1000), STYLE_TRIES);
});
