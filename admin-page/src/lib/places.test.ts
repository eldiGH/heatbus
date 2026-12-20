import assert from 'node:assert/strict';
import { test } from 'node:test';

import { Places } from './places.ts';

// Review, 20.12.2026: every change of view scrolled to the top, the browser's back too.
test('a list is returned to where it was left, and a room’s page opens at its top', () => {
  const places = new Places();
  assert.equal(places.arrive({ view: 'rooms' }), 0, 'never left');
  places.leave({ view: 'rooms' }, 420);
  places.leave({ view: 'room', zone: 3 }, 150);
  assert.equal(places.arrive({ view: 'room', zone: 3 }), 0);
  assert.equal(places.arrive({ view: 'device', path: '5' }), 0);
  assert.equal(places.arrive({ view: 'rooms' }), 420);
  assert.equal(places.arrive({ view: 'devices' }), 0, 'another list');
});
