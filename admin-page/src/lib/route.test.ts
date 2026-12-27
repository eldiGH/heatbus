import assert from 'node:assert/strict';
import { test } from 'node:test';

import { direction, href, opened, parse, sectionOf, type Route } from './route.ts';

test('every view has a fragment that names it again', () => {
  const routes: Route[] = [
    { view: 'rooms' },
    { view: 'room', zone: 0 },
    { view: 'room', zone: 47 },
    { view: 'devices' },
    { view: 'device', path: 'root' },
    { view: 'device', path: '5-3' },
    { view: 'settings' },
    { view: 'week', week: 0 },
    { view: 'week', week: 7 },
  ];
  for (const route of routes) assert.deepEqual(parse(href(route)), route);
  assert.equal(href({ view: 'room', zone: 2 }), '#/rooms/3', 'a zone is written from 1, as its default name is');
});

test('no fragment, and one that names nothing, are the rooms', () => {
  for (const hash of ['', '#', '#/', '#/nowhere', '#/rooms/0', '#/rooms/x', '#/rooms/1/2', '#/settings/1']) {
    assert.deepEqual(parse(hash), { view: 'rooms' }, hash);
  }
  assert.deepEqual(parse('#/devices/0-1'), { view: 'devices' }, 'not a path');
  assert.deepEqual(parse('#/devices/16'), { view: 'devices' }, 'no such port');
});

test('a shared week belongs to the settings, which list it', () => {
  assert.equal(sectionOf({ view: 'week', week: 1 }), 'settings');
  for (const hash of ['#/weeks', '#/weeks/0', '#/weeks/9', '#/weeks/x']) {
    assert.deepEqual(parse(hash), { view: 'settings' }, hash);
  }
});

test('a bookmark of the updates, once a section, leads to the devices', () => {
  assert.deepEqual(parse('#/updates'), { view: 'devices' });
});

test('a room belongs to the rooms and a device to the devices', () => {
  assert.equal(sectionOf({ view: 'room', zone: 3 }), 'rooms');
  assert.equal(sectionOf({ view: 'device', path: '1' }), 'devices');
  assert.equal(sectionOf({ view: 'settings' }), 'settings');
});

test('into a room or on to the next section is to the right, and the way back always the other way', () => {
  // The one order of the views.
  const order = ['rooms', 'rooms/1', 'rooms/2', 'devices', 'devices/root', 'devices/1', 'devices/5', 'devices/5-3'];
  const routes = [...order, 'settings', 'weeks/1', 'weeks/2'].map((hash) => parse(`#/${hash}`));
  routes.forEach((from, i) => {
    routes.forEach((to, j) => {
      assert.equal(direction(from, to), Math.sign(j - i), `${href(from)} to ${href(to)}`);
    });
  });
});

test('a page is opened from a view that lists it, and closed to one', () => {
  const between = (a: string, b: string) => [opened(parse(a), parse(b)), opened(parse(b), parse(a))];
  const both = (name: string | null) => [name, name];
  assert.deepEqual(between('#/rooms', '#/rooms/3'), both('room-2'));
  assert.deepEqual(between('#/devices', '#/devices/5-3'), both('device-5-3'));
  assert.deepEqual(between('#/devices/root', '#/devices/5'), both('device-5'), 'on its ports');
  assert.deepEqual(between('#/devices/5', '#/devices/5-3'), both('device-5-3'));
  assert.deepEqual(between('#/devices/root', '#/devices/5-3'), both(null), 'on another’s port');
  assert.deepEqual(between('#/settings', '#/weeks/2'), both('week-1'));
  assert.deepEqual(between('#/rooms/1', '#/rooms/3'), both(null));
  assert.deepEqual(between('#/rooms', '#/devices'), both(null));
  assert.deepEqual(between('#/rooms/3', '#/devices/5-3'), both(null), 'another section');
});
