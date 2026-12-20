import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  degrees,
  deviceName,
  errorWords,
  heating,
  hectopascals,
  pathWords,
  sourceWords,
  whole,
  zoneName,
} from './format.ts';
import type { Device } from './messages.ts';
import { zone } from './testing.ts';

test('figures as the glass shows them', () => {
  assert.equal(degrees(21.53), '21.5°');
  assert.equal(degrees(null), '–');
  assert.equal(whole(45.08, '%'), '45 %');
  assert.equal(whole(98301, 'Pa'), '98,301 Pa');
  assert.equal(hectopascals(98301), '983 hPa');
  assert.equal(hectopascals(null), '–');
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
  assert.equal(errorWords(['sensor_fault', 'supply_low']), 'sensor fault, supply low');
});

// Review, 20.12.2026: a zone whose unit is silent runs the failsafe's duty, open part of the time.
test('a zone heats while its loop is open, its unit silent or not', () => {
  assert.equal(heating(zone({ open: true, stale: true, regulation: 'lost' })), true);
  assert.equal(heating(zone({ open: false })), false);
});

test('a zone with no name goes by its number, from 1', () => {
  assert.equal(zoneName(zone({ zone: 2, name: null })), 'Zone 3');
  assert.equal(zoneName(zone({ zone: 2, name: 'Hall' })), 'Hall');
});
