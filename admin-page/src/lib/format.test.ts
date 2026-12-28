import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  degrees,
  dutyWords,
  coordinatorWords,
  deviceName,
  errorWords,
  heating,
  heatingWords,
  hectopascals,
  pathWords,
  sourceWords,
  switchWords,
  whole,
  zoneName,
} from './format.ts';
import type { Device } from './messages.ts';
import { zone } from './testing.ts';
import { clock } from './time.ts';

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
  assert.equal(sourceWords('normal'), 'as normal');
  assert.equal(sourceWords('no_clock'), 'as normal: the clock is not set');
  assert.equal(sourceWords('a_new_one'), 'a new one');
  const unit: Device = {
    type: 'device',
    path: '2-1',
    kind: 'room_unit',
    name: null,
    stale: false,
    firmware: null,
    errors: [],
    readings: null,
    since: null,
    channels: null,
    errorCount: null,
    started: null,
    lastError: null,
    failedPolls: null,
    restarts: null,
    crash: null,
    unit: null,
  };
  assert.equal(deviceName(unit, undefined), 'Room unit');
  assert.equal(deviceName({ ...unit, path: 'root', kind: 'coordinator' }, undefined), 'Root coordinator');
  const downstairs: Device = { ...unit, path: '2', kind: 'coordinator', name: 'Downstairs' };
  assert.equal(deviceName(downstairs, undefined), 'Downstairs');
  assert.equal(deviceName({ ...downstairs, path: 'root' }, undefined), 'Downstairs', 'the root by its name too');
  assert.equal(coordinatorWords(downstairs), 'Downstairs');
  assert.equal(coordinatorWords({ ...downstairs, name: null }), 'the coordinator on port 2');
  assert.equal(coordinatorWords({ ...downstairs, path: 'root', name: null }), 'the root coordinator');
  assert.equal(pathWords('2-1'), 'port 2.1');
  assert.equal(errorWords(['port_link']), 'Nothing answers on a port set up for a device');
  assert.equal(errorWords(['sensor_fault', 'supply_low']), 'A sensor of its own is faulty. Its supply voltage is low');
  assert.equal(errorWords(['later_flag']), 'later flag', 'one this page does not know');
});

// Review, 20.12.2026: a zone whose unit is silent runs the failsafe's duty, open part of the time.
test('a zone heats while its loop is open, its unit silent or not', () => {
  assert.equal(heating(zone({ open: true, stale: true, regulation: 'lost' })), true);
  assert.equal(heating(zone({ open: false })), false);
});

// Review, 20.12.2026: "5 of 10 heating" counted a zone with no unit among the ten.
test('the rooms heating are counted among those with a unit', () => {
  const zones = [zone({ open: true }), zone({ zone: 1, open: false }), zone({ zone: 2, unit: null, open: false })];
  assert.equal(heatingWords(zones), '1 of 2 heating');
  assert.equal(heatingWords(zones.slice(1)), 'None heating');
  assert.equal(heatingWords(zones.slice(2)), null);
  assert.equal(heatingWords([]), null);
});

test('a duty cycle says what its loops do and until when', () => {
  const at = Date.parse('2026-12-24T22:34:00Z');
  const hallway = zone({ unit: null, control: 'duty_cycle', share: 30, channels: 1, open: true, switchAt: at });
  assert.equal(dutyWords(hallway, null), `Open now, closes at ${clock(at)}`);
  assert.equal(dutyWords({ ...hallway, open: false }, null), `Closed now, opens at ${clock(at)}`);
  assert.equal(dutyWords({ ...hallway, share: 100, switchAt: null }, null), 'Open all the time');
  assert.equal(dutyWords({ ...hallway, open: false, share: 0, switchAt: null }, null), 'Closed all the time');
  assert.match(dutyWords({ ...hallway, switchAt: null }, null) ?? '', /^Open now; the hour is not known/);
  assert.equal(dutyWords({ ...hallway, regulation: null }, null), 'The coordinator with its loops has not told yet');
  assert.equal(dutyWords({ ...hallway, channels: 0 }, null), 'No loop is set to it yet');
  assert.equal(dutyWords({ ...hallway, unit: '1' }, null), null, 'a unit wins');
  assert.equal(dutyWords(hallway, at - 12 * 60_000), `Open now, closes at ${clock(at)}, in 12 min`);
  assert.equal(heatingWords([hallway]), '1 of 1 heating');
});

test('a loop that time alone switches says when, and one that the temperature switches does not', () => {
  const at = Date.parse('2026-12-24T22:34:00Z');
  const now = at - 6 * 60_000;
  const warm = zone({ open: true, switchAt: at });
  assert.equal(
    switchWords(warm, now),
    `Warm enough: closes at ${clock(at)}, in 6 min, as a loop opens for at least 15 min`,
  );
  const blind = zone({ regulation: 'lost', open: false, switchAt: at });
  assert.equal(switchWords(blind, now), `Opens at ${clock(at)}, in 6 min`);
  assert.equal(switchWords({ ...blind, open: true }, null), `Closes at ${clock(at)}`);
  assert.equal(switchWords(zone(), now), null);
});

test('a zone with no name goes by its number, from 1', () => {
  assert.equal(zoneName(zone({ zone: 2, name: null })), 'Zone 3');
  assert.equal(zoneName(zone({ zone: 2, name: 'Hall' })), 'Hall');
});
