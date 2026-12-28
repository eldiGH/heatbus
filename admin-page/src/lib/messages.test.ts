import assert from 'node:assert/strict';
import { test } from 'node:test';

import { parse, showVersion } from './messages.ts';
import { retryAfter } from './api.ts';

// As `heatbus_node::admin::feed`'s tests write them.
test('the network is read whole, or not at all', () => {
  // As `feed::network`'s test has it.
  const told = {
    type: 'network',
    wifi: 'home',
    open: false,
    state: 'online',
    address: '192.168.1.20',
    ntp: null,
    ntp_source: 'dhcp',
    ntp_address: null,
    scans: 3,
    trying: false,
    tried: { wifi: 'new', outcome: 'not_found' },
  };
  assert.deepEqual(parse(JSON.stringify(told)), told);
  assert.deepEqual(parse(JSON.stringify({ ...told, tried: null })), { ...told, tried: null });
  for (const bad of [
    { tried: 'new' },
    { trying: null },
    { scans: null },
    { open: null },
    { wifi: 1 },
    { state: null },
  ]) {
    assert.equal(parse(JSON.stringify({ ...told, ...bad })), null);
  }
});

test('the broker is read whole, or not at all', () => {
  // As `feed::certificate`'s test has it.
  const served = { type: 'certificate', own: false, names: null, more: 0, until: null, fingerprint: null };
  assert.deepEqual(parse(JSON.stringify(served)), { ...served, names: [] });
  const own = { ...served, own: true, names: 'a.example 192.0.2.7', until: '2027-01-15T08:00:00Z' };
  assert.deepEqual(parse(JSON.stringify(own)), {
    ...own,
    names: ['a.example', '192.0.2.7'],
    until: Date.UTC(2027, 0, 15, 8),
  });
  assert.equal(parse(JSON.stringify({ ...own, until: null })), null);
  // As `feed::mqtt`'s test has it.
  const told = {
    type: 'mqtt',
    host: 'broker.lan',
    port: 9883,
    tls: true,
    check: false,
    commands: true,
    ca: false,
    user: 'heatbus',
    password: true,
    prefix: 'home/heating',
    state: 'connecting',
    failed: 'refused',
  };
  assert.deepEqual(parse(JSON.stringify(told)), told);
  const unset = { ...told, host: null, port: null, user: null, failed: null };
  assert.deepEqual(parse(JSON.stringify(unset)), unset);
  for (const bad of [
    { host: 1 },
    { port: '1' },
    { tls: 1 },
    { check: null },
    { commands: 0 },
    { password: 's3cret' },
    { state: null },
  ])
    assert.equal(parse(JSON.stringify({ ...told, ...bad })), null);
});

test('away is read whole, or not at all', () => {
  // As `feed::away`'s test has it.
  const none = { type: 'away', value: 15, until: null, rooms: [], waiting: [] };
  assert.deepEqual(parse(JSON.stringify(none)), none);
  const runs = { ...none, value: 12.5, until: '2027-01-15T08:00:00Z', rooms: [0, 3], waiting: [7] };
  assert.deepEqual(parse(JSON.stringify(runs)), { ...runs, until: Date.UTC(2027, 0, 15, 8) });
  for (const bad of [{ value: null }, { until: 'soon' }, { rooms: ['0'] }, { waiting: null }])
    assert.equal(parse(JSON.stringify({ ...runs, ...bad })), null);
});

test('the root’s hello and clock', () => {
  assert.deepEqual(parse('{"type":"hello","firmware":[0,107],"protocol":[1,1],"login":"2027-01-15T08:00:00Z"}'), {
    type: 'hello',
    firmware: [0, 107],
    protocol: [1, 1],
    login: Date.parse('2027-01-15T08:00:00Z'),
    page: null,
  });
  assert.deepEqual(parse('{"type":"clock","utc":null,"down":true}'), { type: 'clock', utc: null, down: true });
  assert.deepEqual(parse('{"type":"clock","utc":"2000-01-01T00:00:00Z","down":false}'), {
    type: 'clock',
    utc: 946_684_800_000,
    down: false,
  });
});

test('a type it does not know is kept by name', () => {
  assert.deepEqual(parse('{"type":"weather","stage":1}'), { type: 'unknown', name: 'weather' });
});

test('what the root never sends is refused', () => {
  for (const text of [
    '',
    'null',
    '[]',
    '{}',
    '{"type":7}',
    '{"type":"clock","down":false}',
    '{"type":"clock","utc":null}',
    '{"type":"clock","utc":"yesterday","down":false}',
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
    '{"type":"zone","zone":3,"unit":null,"min":5,"max":24.5,"guard":false,"guard_margin":3.5,"guard_max":21,"wall_hold":7200,"wall_min":18,"wall_max":null,"control":"duty_cycle","share":45,"switch_at":"2026-12-24T22:34:00Z","board":"5","channels":2147483653,"channels_nc":4,"channels_no":1,"lengths":[82.5,null,7],"week":3,"name":"Hall","flat":false,"normal":18,"setpoint":null,"target":null,' +
      '"source":null,"hold":{"until":"2026-12-20T18:00:00Z","then":20},"next":{"at":"2026-12-21T06:00:00Z",' +
      '"setpoint":21},"current":null,"humidity":null,"duty":0,"open":false,"action":"idle","regulation":null,' +
      '"condensation_floor":null,"condensation_capped":false,"clamped":false,"stale":true}',
  );
  assert.equal(zone?.type, 'zone');
  assert.equal(zone.name, 'Hall');
  assert.equal(zone.unit, null);
  assert.deepEqual([zone.min, zone.max, zone.week], [5, 24.5, 3]);
  assert.deepEqual([zone.guard, zone.guardMargin, zone.guardMax], [false, 3.5, 21]);
  assert.deepEqual([zone.wallHold, zone.wallMin, zone.wallMax], [7200, 18, null]);
  assert.deepEqual([zone.control, zone.share, zone.switchAt], ['duty_cycle', 45, Date.parse('2026-12-24T22:34:00Z')]);
  assert.deepEqual(
    [zone.board, zone.channels, zone.nc, zone.no, [...zone.lengths]],
    [
      '5',
      0x8000_0005,
      4,
      1,
      [
        [0, 82.5],
        [31, 7],
      ],
    ],
  );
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
    name: null,
    stale: false,
    firmware: '0.1',
    errors: ['sensor'],
    readings: { temperature: 20.5, humidity: 45.02, co2: 647, voc: 100, nox: 1, pressure: 98300, lux: 150 },
    since: null,
    channels: null,
    errorCount: 0,
    started: null,
    lastError: null,
    failedPolls: null,
    restarts: null,
    crash: null,
    unit: { supply: 23.9, chip: 26, sensorsOk: false, fitted: null, healthy: null, offsets: null },
  });
  // As a root tells it since 24.12.2026: its start, its last error, its line, its sensors and their offsets.
  const told = parse(
    '{"type":"device","path":"1-2","stale":false,"kind":"room_unit","since":null,"fw_version":"0.193","errors":[],' +
      '"error_count":2,"temp_mcu":26,"v_supply":23900,"started":"2026-12-24T08:00:05Z","last_error":"sensor_fault",' +
      '"last_error_at":"2026-12-24T09:30:00Z","failed_polls":3,"restarts":2,"temperature":20.5,"humidity":45.02,"co2":647,' +
      '"voc":100,"nox":1,"pressure":98300,"lux":150,"sensors_ok":true,"fitted":31,"healthy":31,"cal_temp":-0.35,' +
      '"cal_rh":1.50,"cal_co2":0,"cal_pressure":150}',
  );
  assert.equal(told?.type, 'device');
  assert.equal(told.started, Date.parse('2026-12-24T08:00:05Z'));
  assert.deepEqual(told.lastError, { code: 'sensor_fault', at: Date.parse('2026-12-24T09:30:00Z') });
  assert.deepEqual([told.failedPolls, told.restarts], [3, 2]);
  assert.deepEqual(told.unit, {
    supply: 23.9,
    chip: 26,
    sensorsOk: true,
    fitted: 31,
    healthy: 31,
    offsets: { cal_temp: -0.35, cal_rh: 1.5, cal_co2: 0, cal_pressure: 150 },
  });
  // An error whose time is no longer known, and members that are no times.
  const old = parse(
    '{"type":"device","path":"1","stale":false,"kind":"coordinator","fw_version":"0.193","errors":[],' +
      '"started":null,"last_error":"port_link","last_error_at":null,"failed_polls":255}',
  );
  assert.deepEqual(old?.type === 'device' && old.lastError, { code: 'port_link', at: null });
  // Its last crash, as a root tells it since 27.12.2026; one that is malformed spoils the message.
  const crashed = (crash: string) =>
    parse(
      `{"type":"device","path":"1","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],"crash":${crash}}`,
    );
  const panic = crashed('{"kind":"panic","version":"0.244","ran":20,"starts":1,"place":2621051632,"line":512}');
  assert.deepEqual(panic?.type === 'device' && panic.crash, {
    kind: 'panic',
    version: '0.244',
    ran: 20,
    starts: 1,
    place: 0x9c3a12f0,
    line: 512,
  });
  const none = crashed('null');
  assert.equal(none?.type === 'device' && none.crash, null);
  assert.equal(crashed('{"kind":"tired","version":"0.244","ran":20,"starts":1,"place":0,"line":0}'), null);
  assert.equal(crashed('{"kind":"hang","version":"0.244","ran":20,"starts":1,"place":0}'), null);
  // A coordinator's name, as the root keeps it for its place; none where it is empty, or a root tells none.
  assert.equal(old?.type === 'device' && old.name, null);
  const named = (name: string) =>
    parse(
      `{"type":"device","path":"1","stale":false,"kind":"coordinator","name":${name},"fw_version":"0.1","errors":[]}`,
    );
  const downstairs = named('"Parter"');
  assert.equal(downstairs?.type === 'device' && downstairs.name, 'Parter');
  const nameless = named('""');
  assert.equal(nameless?.type === 'device' && nameless.name, null);
  assert.equal(named('7'), null);
  const odd = '{"type":"device","path":"1","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],';
  assert.equal(parse(`${odd}"started":"soon"}`), null);
  assert.equal(parse(`${odd}"last_error":7}`), null);
  const root = parse(
    '{"type":"device","path":"root","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],' +
      '"wifi_rssi":null,"clock":"memory"}',
  );
  assert.equal(root?.type === 'device' && root.readings, null);
  assert.equal(root?.type === 'device' && root.unit, null);
  assert.equal(root?.type === 'device' && root.errorCount, null, 'a root that tells none');
  assert.deepEqual(parse('{"type":"zone","zone":3,"gone":true}'), { type: 'gone', what: { zone: 3 } });
  assert.deepEqual(parse('{"type":"device","path":"1","gone":true}'), { type: 'gone', what: { path: '1' } });
});

test('a coordinator’s channels are told one by one, and a silent device since when', () => {
  // Channel 0 open and fed (NC), 1 held open by the minimum length, 2 and 4 closed and waiting to be fed, 3 in no zone.
  const k = parse(
    '{"type":"device","path":"5","stale":true,"kind":"coordinator","since":"2026-12-21T10:00:00Z",' +
      '"fw_version":"0.1","errors":[],"error_count":0,' +
      '"channels":{"zones":[4,5,47,null,6],"nc":1,"open":3,"kept":2,"fed":1,"waiting":20,"next":"2026-12-21T10:00:07Z"}}',
  );
  assert.equal(k?.type, 'device');
  assert.equal(k.since, Date.parse('2026-12-21T10:00:00Z'));
  assert.deepEqual(k.channels, [
    { zone: 4, nc: true, valve: 'open', feed: 'on', turn: null, test: null },
    { zone: 5, nc: false, valve: 'kept_open', feed: 'off', turn: null, test: null },
    { zone: 47, nc: false, valve: 'closed', feed: 'waiting', turn: Date.parse('2026-12-21T10:00:07Z'), test: null },
    { zone: null, nc: false, valve: 'closed', feed: 'off', turn: null, test: null },
    { zone: 6, nc: false, valve: 'closed', feed: 'waiting', turn: Date.parse('2026-12-21T10:00:37Z'), test: null },
  ]);
  // Channel 4 closed by hand takes its turn before channel 2.
  const tested = parse(
    '{"type":"device","path":"5","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],"channels":' +
      '{"zones":[4,5,47,null,6],"nc":1,"open":3,"kept":2,"fed":1,"waiting":20,"next":"2026-12-21T10:00:07Z",' +
      '"test":{"channel":4,"zone":null,"open":false,"until":"2026-12-21T10:09:00Z"}}}',
  );
  assert.equal(tested?.type, 'device');
  assert.deepEqual(
    tested.channels?.map(({ turn, test: by }) => [turn, by]),
    [
      [null, null],
      [null, null],
      [Date.parse('2026-12-21T10:00:37Z'), null],
      [null, null],
      [Date.parse('2026-12-21T10:00:07Z'), { until: Date.parse('2026-12-21T10:09:00Z'), room: false }],
    ],
  );
  // Every loop of zone 47, which is channels 2 and 3 here.
  const room = (test: string) =>
    parse(
      '{"type":"device","path":"5","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],"channels":' +
        `{"zones":[4,5,47,47,6],"nc":0,"open":0,"kept":0,"fed":0,"waiting":31,"next":"2026-12-21T10:00:00Z","test":${test}}}`,
    );
  const whole = room('{"channel":null,"zone":47,"open":false,"until":null}');
  assert.equal(whole?.type, 'device');
  assert.deepEqual(
    whole.channels?.map(({ turn, test: by }) => [new Date(turn ?? 0).toISOString().slice(14, 19), by?.room]),
    [
      ['01:00', undefined],
      ['01:30', undefined],
      ['00:00', true],
      ['00:30', true],
      ['02:00', undefined],
    ],
  );
  for (const bad of ['{"channel":1,"zone":2,"open":true,"until":null}', '{"open":true,"until":null}', '3']) {
    assert.equal(room(bad), null, bad);
  }
  // The last channel a board can have: bit 31.
  const wide = parse(
    '{"type":"device","path":"root","stale":false,"kind":"coordinator","fw_version":"0.1","errors":[],' +
      `"channels":{"zones":[${'null,'.repeat(31)}3],"nc":0,"open":2147483648,"kept":0,"fed":4294967295,"waiting":0,"next":null}}`,
  );
  assert.equal(wide?.type, 'device');
  assert.deepEqual(wide.channels?.[31], { zone: 3, nc: false, valve: 'open', feed: 'on', turn: null, test: null });
  assert.equal(wide.since, null, 'the root’s own tells none');
  for (const bad of [
    '{"zones":[1.5],"nc":0,"open":0,"kept":0,"fed":0,"waiting":0,"next":null}',
    '{"zones":[],"nc":0}',
    '{"zones":[1],"nc":0,"open":0,"kept":0,"fed":0,"waiting":0,"next":null,"test":7}',
    '{"zones":[1],"nc":0,"open":0,"kept":0,"fed":0,"waiting":0,"next":null,"test":{"channel":0,"until":"then"}}',
    '7',
  ]) {
    const text = `{"type":"device","path":"5","stale":false,"kind":"coordinator","fw_version":null,"errors":[],"channels":${bad}}`;
    assert.equal(parse(text), null, bad);
  }
  assert.equal(
    parse('{"type":"device","path":"1","stale":true,"kind":"room_unit","fw_version":null,"errors":[],"since":"then"}'),
    null,
  );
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

test('what the glass shows, and the time zone', () => {
  const text =
    '{"type":"house","language":"polish","clock_show":"time","time_format":"h24","date_format":"iso","accent":"amber",' +
    '"actuator_type":"normally_closed",' +
    '"tz_offset":60,"dst_save":60,"dst_start":350,"dst_start_time":120,"dst_end":1050,"dst_end_time":180}';
  assert.deepEqual(parse(text), {
    type: 'house',
    glass: { language: 'polish', clock_show: 'time', time_format: 'h24', date_format: 'iso', accent: 'amber' },
    actuators: 'normally_closed',
    timeZone: {
      tz_offset: 60,
      dst_save: 60,
      dst_start: 350,
      dst_start_time: 120,
      dst_end: 1050,
      dst_end_time: 180,
    },
  });
  assert.equal(parse(text.replace('350', 'null')), null);
  assert.equal(parse(text.replace('"amber"', '3')), null);
  assert.equal(parse(text.replace('normally_closed', 'motorised')), null);
});

test('a result names its ask and why it was refused, if it was', () => {
  assert.deepEqual(parse('{"type":"result","id":7,"error":null}'), {
    type: 'result',
    id: 7,
    error: null,
    cells: null,
    levels: null,
    changed: null,
    networks: null,
    told: {},
  });
  assert.deepEqual(parse('{"type":"result","id":8,"error":"no_unit"}'), {
    type: 'result',
    id: 8,
    error: 'no_unit',
    cells: null,
    levels: null,
    changed: null,
    networks: null,
    told: {},
  });
  // A week read: its cells, its levels and where each was last changed, with the result.
  const week = '{"type":"result","id":9,"error":null,"cells":"0110","levels":[21,null],"changed":[["wall",null],null]}';
  assert.deepEqual(parse(week), {
    type: 'result',
    id: 9,
    error: null,
    cells: '0110',
    levels: [21, null],
    changed: [['wall', null], null],
    networks: null,
    told: {},
  });
  assert.equal(parse('{"type":"result","id":9,"error":null,"cells":7}'), null);
  assert.equal(parse('{"type":"result","id":9,"error":null,"cells":"0","levels":"21"}'), null);
  // The networks around the root.
  const around = parse('{"type":"result","id":9,"error":null,"networks":[["Home",-61,false]]}');
  assert.deepEqual(around?.type === 'result' && around.networks, [{ ssid: 'Home', rssi: -61, open: false }]);
  assert.equal(parse('{"type":"result","id":9,"error":null,"networks":[["Home"]]}'), null);
  // What a backup reads comes as it is: `lib/restore.ts` checks it.
  const read = parse('{"type":"result","id":9,"error":null,"zone":5,"set":{"min":16}}');
  assert.deepEqual(read?.type === 'result' && read.told, { zone: 5, set: { min: 16 } });
  assert.equal(parse('{"type":"result","error":null}'), null);
  assert.equal(parse('{"type":"result","id":7}'), null);
});

test('a rollout is read a port at a time, as the root and node-sim send it', () => {
  const text =
    '{"type":"rollout","path":"5","version":"0.125","paused":false,"ports":[["sending",64,false,null],null,' +
    '["halted",null,true,"trial_port"],["none",null,true,null],["none",null,false,null],' +
    '["settling",null,false,"cut_off"]]}';
  assert.deepEqual(parse(text), {
    type: 'rollout',
    path: '5',
    version: '0.125',
    paused: false,
    ports: [
      { state: 'sending', progress: 64, failed: false, error: null },
      null,
      { state: 'halted', progress: null, failed: true, error: 'trial_port' },
      { state: 'done', progress: null, failed: true, error: null },
      null,
      { state: 'settling', progress: null, failed: false, error: 'cut_off' },
    ],
  });
  const none = '{"type":"rollout","path":"root","version":null,"paused":true,"ports":[]}';
  assert.equal(parse(none)?.type, 'rollout');
  assert.equal(parse(text.replace('"trial_port"', '7')), null, 'a reason that is no name');
  assert.equal(parse(text.replace('"sending"', '"dancing"')), null, 'a state it does not know');
  assert.equal(parse(text.replace('"paused":false,', '')), null);
});

test('the root’s own update is read', () => {
  const text = '{"type":"update","state":"receiving","error":"none","version":"0.125","received":4096,"size":1500000}';
  assert.deepEqual(parse(text), {
    type: 'update',
    state: 'receiving',
    error: 'none',
    version: '0.125',
    received: 4096,
    size: 1_500_000,
    trial: null,
  });
  const trying = parse(
    '{"type":"update","state":"trial","error":"none","version":null,"received":0,"size":0,"trial":12}',
  );
  assert.equal(trying?.type === 'update' && trying.trial, 12);
  assert.equal(parse(text.replace('receiving', 'napping')), null);
  assert.equal(
    parse('{"type":"update","state":"idle","error":"none","version":null,"received":0,"size":0}')?.type,
    'update',
  );
});

test('a coordinator’s own settings are read, and none of an older build’s', () => {
  const told =
    '{"type":"board","path":"5","ports":["room_unit",null],"takes":{"room_unit":3,"uplink_slave":0,' +
    '"uplink_master":3,"actuator_out":0},"uplink":2,"min_open":30.5}';
  assert.deepEqual(parse(told), {
    type: 'board',
    path: '5',
    ports: ['room_unit', null],
    takes: { room_unit: 3, uplink_slave: 0, uplink_master: 3, actuator_out: 0 },
    uplink: 2,
    minOpen: 30.5,
  });
  const older = parse(told.replace('30.5', 'null').replace('"uplink":2', '"uplink":null'));
  assert.ok(older?.type === 'board' && older.minOpen === null && older.uplink === null);
  for (const [good, bad] of [
    ['"room_unit",null', '"something"'],
    ['"room_unit":3', '"room_unit":"3"'],
    ['"path":"5"', '"path":""'],
    ['"min_open":30.5', '"min_open":"30"'],
  ] as const) {
    assert.equal(parse(told.replace(good, bad)), null, bad);
  }
});
