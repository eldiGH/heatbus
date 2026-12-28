// What the tests build their houses from: a zone and a device as the simulated house sends them
// (`heatbus-node-sim --root`), each with what a test changes.

import assert from 'node:assert/strict';

import { type Certificate, type Device, type Mqtt, type Zone, parse } from './messages.ts';

const ZONE =
  '{"type":"zone","zone":0,"unit":"1","name":"Living room","min":5,"max":30,"guard":true,"guard_margin":5,"guard_max":22,"wall_hold":0,"wall_min":null,"wall_max":null,"control":"room_unit","share":30,"switch_at":null,"board":"root","channels":0,"channels_nc":0,"channels_no":0,"lengths":[],"week":0,"flat":false,"normal":21.5,"setpoint":21.5,' +
  '"target":21.5,"source":"normal","hold":null,"next":null,"current":20.6,"humidity":45.08,"duty":100,' +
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
    name: null,
    stale: false,
    firmware: '0.1',
    errors: [],
    readings: null,
    since: null,
    channels: null,
    errorCount: 0,
    started: null,
    lastError: null,
    failedPolls: null,
    restarts: null,
    crash: null,
    unit: null,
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
  commands: true,
  ca: false,
  user: 'heatbus',
  password: true,
  prefix: 'heatbus',
  state: 'online',
  failed: null,
};

/** A certificate of the owner's own that the page is served under. */
export const OWN_CERTIFICATE: Certificate = {
  type: 'certificate',
  own: true,
  names: ['heatbus.example.com', '192.0.2.7'],
  more: 0,
  until: Date.UTC(2027, 2, 1),
  fingerprint: 'a7'.repeat(32),
};
