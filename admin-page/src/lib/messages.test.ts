import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parse, showVersion } from './messages.ts';
import { retryAfter } from './api.ts';

// As `heatbus_node::admin::feed`'s tests write them.
test('the root’s hello and clock', () => {
  assert.deepEqual(parse('{"type":"hello","firmware":[0,107],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}'), {
    type: 'hello',
    firmware: [0, 107],
    protocol: [1, 1],
    login: Date.parse('2027-01-15T08:00:00Z'),
  });
  assert.deepEqual(parse('{"type":"clock","utc":null}'), { type: 'clock', utc: null });
  assert.deepEqual(parse('{"type":"clock","utc":"2000-01-01T00:00:00Z"}'), { type: 'clock', utc: 946_684_800_000 });
});

test('a type it does not know is kept by name', () => {
  assert.deepEqual(parse('{"type":"rollout","stage":1}'), { type: 'unknown', name: 'rollout' });
});

test('what the root never sends is refused', () => {
  for (const text of [
    '',
    'null',
    '[]',
    '{}',
    '{"type":7}',
    '{"type":"clock"}',
    '{"type":"clock","utc":"yesterday"}',
    '{"type":"hello","firmware":[0],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}',
    '{"type":"hello","firmware":[0,1.5],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}',
    '{"type":"hello","firmware":[0,1],"protocol":[1,1]}',
  ]) {
    assert.equal(parse(text), null, text);
  }
});

test('versions as the tools show them', () => {
  assert.equal(showVersion([0, 111]), '0.111');
});

test('Retry-After in seconds, at least one', () => {
  assert.equal(retryAfter('30'), 30);
  assert.equal(retryAfter(null), 1);
  assert.equal(retryAfter('0'), 1);
  assert.equal(retryAfter('soon'), 1);
});

// As `heatbus_node::admin::watch`'s tests and the simulated house send them.
test('a zone, a device and what went', () => {
  const zone = parse(
    '{"type":"zone","zone":3,"unit":null,"min":5,"max":24.5,"week":3,"name":"Hall","mode":"auto","normal":18,"setpoint":null,"target":null,' +
      '"source":null,"hold":{"until":"2026-12-20T18:00:00Z","then":20},"next":{"at":"2026-12-21T06:00:00Z",' +
      '"setpoint":21},"current":null,"humidity":null,"duty":0,"open":false,"action":"idle","regulation":null,' +
      '"condensation_floor":null,"condensation_capped":false,"clamped":false,"stale":true}',
  );
  assert.equal(zone?.type, 'zone');
  assert.equal(zone.name, 'Hall');
  assert.equal(zone.unit, null);
  assert.deepEqual([zone.min, zone.max, zone.week], [5, 24.5, 3]);
  assert.deepEqual(zone.hold, { until: Date.parse('2026-12-20T18:00:00Z'), then: 20 });
  assert.deepEqual(zone.next, { at: Date.parse('2026-12-21T06:00:00Z'), setpoint: 21 });
  const unit = parse(
    '{"type":"device","path":"2-1","stale":false,"kind":"room_unit","fw_version":"0.1","errors":["sensor"],' +
      '"error_count":0,"temp_mcu":26,"v_supply":23900,"temperature":20.5,"humidity":45.02,"co2":647,"voc":100,' +
      '"nox":1,"pressure":98300,"lux":150,"sensors_ok":false}',
  );
  assert.deepEqual(unit, {
    type: 'device',
    path: '2-1',
    kind: 'room_unit',
    stale: false,
    firmware: '0.1',
    errors: ['sensor'],
    readings: { temperature: 20.5, humidity: 45.02, co2: 647, pressure: 98300, lux: 150 },
  });
  const root = parse(
    '{"type":"device","path":"root","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],' +
      '"wifi_rssi":null,"clock":"memory"}',
  );
  assert.equal(root?.type === 'device' && root.readings, null);
  assert.deepEqual(parse('{"type":"zone","zone":3,"gone":true}'), { type: 'gone', what: { zone: 3 } });
  assert.deepEqual(parse('{"type":"device","path":"1","gone":true}'), { type: 'gone', what: { path: '1' } });
});

test('a zone or device the root never sends is refused', () => {
  for (const text of [
    '{"type":"zone","zone":-1,"gone":true}',
    '{"type":"zone","zone":0}',
    '{"type":"device","path":"","gone":true}',
    '{"type":"device","path":"1","kind":"toaster","stale":false,"fw_version":null,"errors":[]}',
    '{"type":"device","path":"1","kind":"coordinator","stale":false,"fw_version":null,"errors":[3]}',
  ]) {
    assert.equal(parse(text), null, text);
  }
});

test('a result names its ask and why it was refused, if it was', () => {
  assert.deepEqual(parse('{"type":"result","id":7,"error":null}'), { type: 'result', id: 7, error: null, cells: null });
  assert.deepEqual(parse('{"type":"result","id":8,"error":"no_unit"}'), {
    type: 'result',
    id: 8,
    error: 'no_unit',
    cells: null,
  });
  // A week read: its cells with the result.
  assert.deepEqual(parse('{"type":"result","id":9,"error":null,"cells":"vr6+"}'), {
    type: 'result',
    id: 9,
    error: null,
    cells: 'vr6+',
  });
  assert.equal(parse('{"type":"result","id":9,"error":null,"cells":7}'), null);
  assert.equal(parse('{"type":"result","error":null}'), null);
  assert.equal(parse('{"type":"result","id":7}'), null);
});
