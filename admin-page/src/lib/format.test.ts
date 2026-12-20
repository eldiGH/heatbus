import assert from 'node:assert/strict';
import { test } from 'node:test';

import { degrees, deviceName, pathWords, sourceWords, whole } from './format.ts';
import type { Device } from './messages.ts';

test('figures as the glass shows them', () => {
  assert.equal(degrees(21.53), '21.5°');
  assert.equal(degrees(null), '–');
  assert.equal(whole(45.08, '%'), '45 %');
  assert.equal(whole(98301, 'Pa'), '98,301 Pa');
});

test('words for sources, devices and paths', () => {
  assert.equal(sourceWords('schedule'), 'by its schedule');
  assert.equal(sourceWords('no_clock'), 'set by hand: the clock is not set');
  assert.equal(sourceWords('a_new_one'), 'a new one');
  const unit: Device = {
    type: 'device',
    path: '2-1',
    kind: 'room_unit',
    stale: false,
    firmware: null,
    errors: [],
    readings: null,
  };
  assert.equal(deviceName(unit, undefined), 'Room unit');
  assert.equal(deviceName({ ...unit, path: 'root', kind: 'coordinator' }, undefined), 'Root coordinator');
  assert.equal(pathWords('2-1'), 'port 2 › 1');
});
