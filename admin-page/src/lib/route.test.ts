import assert from 'node:assert/strict';
import { test } from 'node:test';

import { href, parse, sectionOf, type Route } from './route.ts';

test('every view has a fragment that names it again', () => {
  const routes: Route[] = [
    { view: 'rooms' },
    { view: 'room', zone: 0 },
    { view: 'room', zone: 47 },
    { view: 'devices' },
    { view: 'device', path: 'root' },
    { view: 'device', path: '5-3' },
    { view: 'updates' },
    { view: 'settings' },
  ];
  for (const route of routes) assert.deepEqual(parse(href(route)), route);
  assert.equal(href({ view: 'room', zone: 2 }), '#/rooms/3', 'a zone is written from 1, as its default name is');
});

test('no fragment, and one that names nothing, are the rooms', () => {
  for (const hash of ['', '#', '#/', '#/nowhere', '#/rooms/0', '#/rooms/x', '#/rooms/1/2', '#/updates/1']) {
    assert.deepEqual(parse(hash), { view: 'rooms' }, hash);
  }
  assert.deepEqual(parse('#/devices/0-1'), { view: 'devices' }, 'not a path');
  assert.deepEqual(parse('#/devices/16'), { view: 'devices' }, 'no such port');
});

test('a room belongs to the rooms and a device to the devices', () => {
  assert.equal(sectionOf({ view: 'room', zone: 3 }), 'rooms');
  assert.equal(sectionOf({ view: 'device', path: '1' }), 'devices');
  assert.equal(sectionOf({ view: 'updates' }), 'updates');
});
