// What the tests build their houses from: a zone and a device as the simulated house sends them
// (`heatbus-node-sim --root`), each with what a test changes.

import assert from 'node:assert/strict';

import { type Device, type Mqtt, type Zone, parse } from './messages.ts';

const ZONE =
  '{"type":"zone","zone":0,"unit":"1","name":"Living room","min":5,"max":30,"guard":true,"guard_margin":5,"guard_max":22,"wall_hold":0,"wall_forever":false,"board":"root","channels":0,"channels_other":0,"loops":null,"week":0,"mode":"auto","normal":21.5,"setpoint":21.5,' +
  '"target":21.5,"source":"manual","hold":null,"next":null,"current":20.6,"humidity":45.08,"duty":100,' +
  '"open":true,"action":"heating","regulation":"ok","condensation_floor":null,"condensation_capped":false,' +
  '"clamped":false,"stale":false}';

/** A zone as the feed sends it, with `change`. */
export function zone(change: Partial<Zone> = {}): Zone {
  const z = parse(ZONE);
  assert.equal(z?.type, 'zone');
  return { ...z, ...change };
}

/** A device at `path` that answers, with `change`. */
export function device(path: string, change: Partial<Device> = {}): Device {
  return {
    type: 'device',
    path,
    kind: 'room_unit',
    stale: false,
    firmware: '0.1',
    errors: [],
    readings: null,
    since: null,
    channels: null,
    ...change,
  };
}

/** A broker the root is connected to. */
export const BROKER: Mqtt = {
  type: 'mqtt',
  host: 'broker.local',
  port: null,
  tls: false,
  check: true,
  ca: false,
  user: 'heatbus',
  password: true,
  prefix: 'heatbus',
  state: 'online',
  failed: null,
};
