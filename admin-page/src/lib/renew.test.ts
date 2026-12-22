import assert from 'node:assert/strict';
import { test } from 'node:test';

import { READY_TRIES, Renewal, type Renewed, pageId } from './renew.ts';

const settle = () => new Promise((resolve) => setImmediate(resolve));
const OLD = '/assets/index-a.css /assets/index-a.js';
const NEW = '/assets/index-b.css /assets/index-b.js';

/** A page loaded from `own`, whose reloads the test sees. */
function bench(own = OLD) {
  const world = {
    busy: false,
    tried: null as string | null,
    reloads: 0,
    state: 'current' as Renewed,
    did: [] as string[],
    busyFor: 0,
  };
  const renewal = new Renewal({
    own,
    busy: () => world.busy,
    tried: () => world.tried,
    remember: (page) => (world.tried = page),
    leave: () => {
      world.did.push('leave');
      return Promise.resolve();
    },
    ready: () => {
      world.did.push('ask');
      return Promise.resolve(world.busyFor-- <= 0);
    },
    wait: () => Promise.resolve(),
    reload: () => {
      world.did.push('reload');
      world.reloads += 1;
    },
    back: () => world.did.push('back'),
  });
  renewal.subscribe((state) => (world.state = state));
  return { renewal, world };
}

test('a page left open over an update loads the new one, its connection given back first', async () => {
  const { renewal, world } = bench();
  renewal.opened(OLD);
  assert.deepEqual([world.reloads, world.state], [0, 'current']);
  renewal.opened(NEW);
  await settle();
  assert.deepEqual([world.did, world.state], [['leave', 'ask', 'reload'], 'renewing']);
});

test('one with something unsaved says so instead, until the root has its page again', () => {
  const { renewal, world } = bench();
  world.busy = true;
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.state], [0, 'outdated']);
  // The new release went back.
  renewal.opened(OLD);
  assert.equal(world.state, 'current');
});

// Bench, 22.12.2026: a page renewed while another was open was replaced by the root's "heatbus is busy".
test('a busy root is asked again, and one that stays busy leaves the page as it is, saying so', async () => {
  const soon = bench();
  soon.world.busyFor = 2;
  soon.renewal.opened(NEW);
  await settle();
  assert.deepEqual(soon.world.did, ['leave', 'ask', 'ask', 'ask', 'reload']);
  const { renewal, world } = bench();
  world.busyFor = 1000;
  renewal.opened(NEW);
  await settle();
  assert.deepEqual(world.did, ['leave', ...Array<string>(READY_TRIES).fill('ask'), 'back']);
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.state], [0, 'outdated']);
});

test('a reload that did not bring the new page is not made again', () => {
  const { renewal, world } = bench();
  world.tried = NEW;
  renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.state], [0, 'outdated']);
});

test('a root that does not say, or a page not of its build, changes nothing', () => {
  const { renewal, world } = bench();
  renewal.opened(null);
  const dev = bench(pageId(['/src/main.ts', '/@vite/client', null]));
  dev.renewal.opened(NEW);
  assert.deepEqual([world.reloads, world.state, dev.world.reloads, dev.world.state], [0, 'current', 0, 'current']);
});

test('a page is named by what its entry loads, sorted', () => {
  assert.equal(pageId(['/assets/index-b.js', '/assets/index-b.css']), NEW);
  // As a stylesheet asked for again has it (`main.ts`; review, 22.12.2026: such a page took itself for another).
  assert.equal(pageId(['/assets/index-b.js', 'https://heatbus.test/assets/index-b.css']), NEW);
});
