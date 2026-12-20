import assert from 'node:assert/strict';
import { test } from 'node:test';

import { degrees, deviceName, heating, pathWords, sourceWords, whole, zoneTrouble } from './format.ts';
import { type Device, parse } from './messages.ts';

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

// Review, 20.12.2026: a zone whose unit is silent runs the failsafe's duty, open part of the time.
test('a zone with a silent unit is heating while open, and its trouble names the failsafe', () => {
  const zone = parse(
    '{"type":"zone","zone":0,"unit":"1","name":"Hall","mode":"auto","normal":20,"setpoint":null,"target":null,' +
      '"source":null,"hold":null,"next":null,"current":null,"humidity":null,"duty":0.3,"open":true,' +
      '"action":"heating","regulation":"lost","condensation_floor":null,"condensation_capped":false,' +
      '"clamped":false,"stale":true}',
  );
  assert.equal(zone?.type, 'zone');
  assert.equal(heating(zone), true);
  assert.equal(
    zoneTrouble(zone),
    'Its room unit does not answer. No reading for 30 min: a safe share of the time open',
  );
  assert.equal(
    zoneTrouble({ ...zone, regulation: 'holding' }),
    'Its room unit does not answer. No reading for 5 min: regulating on the last one',
  );
  assert.equal(zoneTrouble({ ...zone, regulation: 'ok' }), 'Its room unit does not answer');
  assert.equal(heating({ ...zone, open: false }), false);
});
