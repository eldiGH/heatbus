import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Renewal, pageId } from './renew.ts';

const OLD = '/assets/index-a.css /assets/index-a.js';
const NEW = '/assets/index-b.css /assets/index-b.js';

/** A page loaded from `own`, whose reloads the test sees. */
function bench(own = OLD) {
  const world = { busy: false, tried: null as string | null, reloads: 0, outdated: false };
  const renewal = new Renewal({
    own,
    busy: () => world.busy,
    tried: () => world.tried,
    reload: (page) => {
      world.tried = page;
      world.reloads += 1;
    },
  });
  renewal.subscribe((outdated) => (world.outdated = outdated));
  return { renewal, world };
}

test('a page left open over an update loads the new one', () => {
  const { renewal, world } = bench();
  renewal.opened(OLD);
  assert.deepEqual([world.reloads, world.outdated], [0, false]);
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.outdated], [1, false]);
});

test('one with something unsaved says so instead, until the root has its page again', () => {
  const { renewal, world } = bench();
  world.busy = true;
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.outdated], [0, true]);
  // The new release went back.
  renewal.opened(OLD);
  assert.equal(world.outdated, false);
});

test('a reload that did not bring the new page is not made again', () => {
  const { renewal, world } = bench();
  world.tried = NEW;
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.outdated], [0, true]);
});

test('a root that does not say, or a page not of its build, changes nothing', () => {
  const { renewal, world } = bench();
  renewal.opened(null);
  const dev = bench(pageId(['/src/main.ts', '/@vite/client', null]));
  dev.renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.outdated, dev.world.reloads, dev.world.outdated], [0, false, 0, false]);
});

test('a page is named by what its entry loads, sorted', () => {
  assert.equal(pageId(['/assets/index-b.js', '/assets/index-b.css']), NEW);
});
