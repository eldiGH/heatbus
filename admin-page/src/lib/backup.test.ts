import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { readBackup, sameZone, writeBackup } from './backup.ts';

/** The file that the `heatbus` tool's tests read and write too (`tools/heatbus/tests/backup.rs`). */
const SHARED = readFileSync(new URL('../../../tools/heatbus/tests/data/house.toml', import.meta.url), 'utf8');

function config(text: string) {
  const read = readBackup(text);
  assert.ok('config' in read, 'error' in read ? read.error : '');
  return read.config;
}

test('the shared file is read, and written back word for word', () => {
  const read = config(SHARED);
  assert.deepEqual(read.house, {
    accent: 'blue',
    actuator_type: 'normally_open',
    clock_show: 'time',
    language: 'english',
    dst_start: 350,
    dst_start_time: 120,
    tz_offset: -210,
  });
  assert.equal(read.minOpen, 30);
  assert.deepEqual(
    [...read.ports],
    [
      [1, 'room_unit'],
      [3, 'uplink_slave'],
    ],
  );
  const { ca, ...network } = read.network;
  assert.deepEqual(network, {
    root: true,
    wifi: 'home "2"',
    ntp: 'ntp.example',
    mqtt: 'broker.example',
    port: 8884,
    tls: true,
    check: false,
    commands: false,
    user: 'heat\\bus',
    prefix: 'house',
    frame: 'https://ha.example',
  });
  assert.equal(ca[0], 0x30);
  assert.deepEqual(
    [...read.boards],
    [
      ['1', 0],
      ['2-1', 42.5],
    ],
  );
  assert.deepEqual(
    [...read.units],
    [
      ['1-1', {}],
      ['3', { cal_co2: -40, cal_rh: 1.5, cal_pressure: -5, cal_temp: -0.35 }],
    ],
  );
  assert.deepEqual(
    read.shared?.map(({ at, name, zones, cells }) => [at, name, zones, cells.filter((level) => level > 0).length]),
    [
      [0, 'Nights', [3, 47], 20],
      [1, 'All "Normal"', [], 0],
    ],
  );
  const [living, third, attic] = read.zones;
  assert.deepEqual(living?.loops, {
    board: 'root',
    channels: 0b101,
    nc: 0b100,
    no: 0,
    lengths: new Map([
      [0, 42.5],
      [2, 20],
    ]),
  });
  assert.deepEqual(
    [third?.unit, third?.name, third?.loops],
    [null, '', { board: '2-1', channels: 0, nc: 0, no: 0, lengths: new Map() }],
  );
  assert.deepEqual(third?.settings, { guard_max: 23, wall_hold: 0, wall_max: 22, wall_min: 0 });
  assert.equal(attic?.name, 'Attic "north"');
  assert.equal('unit' in attic, false);
  assert.equal(writeBackup(read), SHARED);
});

test('a text comes back whatever is in it', () => {
  const read = config('[network]\nroot = true\n');
  for (const wifi of ['plain', '"', '\\', "it's", 'it\'s "x"\\', 'zażółć', '#[x]=', '\x01\x7f', "'''", ' a ']) {
    const text = writeBackup({ ...read, network: { ...read.network, wifi } });
    assert.equal(config(text).network.wifi, wifi, text);
  }
});

test('ports beyond nine go in the tool’s order, and channel 31 is one', () => {
  const read = config('[ports.10]\nmode = "room_unit"\n[ports.2]\nmode = "room_unit"\n');
  assert.equal(writeBackup(read), '[ports.10]\nmode = "room_unit"\n\n[ports.2]\nmode = "room_unit"\n');
  const zone = config('[[zone]]\nnumber = 1\nactuators = { board = "2", channels = "31,0" }\n');
  assert.equal(zone.zones[0]?.loops?.channels, 0x8000_0001);
  assert.ok(writeBackup(zone).includes('channels = "0,31"'));
});

test('no week that rooms share is said as such, and a file from before them says nothing', () => {
  const none = config('name = "Root"\nshared_week = []\n');
  assert.deepEqual(none.shared, []);
  assert.equal(writeBackup(none), 'name = "Root"\nshared_week = []\n');
  assert.equal(config('name = "Root"\n').shared, null);
});

test('a file that is no backup is refused, with what is wrong', () => {
  const cases: [text: string, error: RegExp][] = [
    ['', /Nothing is set/],
    ['# nothing\n', /Nothing is set/],
    ['[package]\nname = "x"\n', /package is nothing a backup has/],
    ['min_open = \n', /line 1/],
    ['[[zones]]\nnumber = 0\n', /zones is nothing/],
    ['[network]\nssid = "home"\n', /ssid is nothing/],
    ['[network]\nmqtt_ca = "rubbish"\n', /no certificate/],
    [`[network]\nwifi = "${'x'.repeat(33)}"\n`, /at most 32 bytes/],
    ['[network]\nmqtt_port = "1"\n', /a number from 0/],
    ['[network]\nroot = "yes"\n', /true or false/],
    ['[ports.1]\nmodus = "x"\n', /modus is nothing/],
    ['[ports.1]\nmode = "x"\n', /none of/],
    ['[ports.16]\nmode = "room_unit"\n', /1 to 15/],
    ['[house]\naccent = 1\n', /a text in quotes/],
    ['[house]\ncolour = "red"\n', /no setting/],
    ['[zone]\nnumber = 1\n', /two brackets/],
    ['[[zone]]\nname = "x"\n', /number is missing/],
    ['[[zone]]\nnumber = 48\n', /from 0 to 47/],
    ['[[zone]]\nnumber = 3\nname = "One"\n[[zone]]\nnumber = 3\n', /twice/],
    [
      '[[zone]]\nnumber = 3\nunit = "2,1"\n[[zone]]\nnumber = 0\nunit = " 2,1"\n',
      /Zone 0: unit: zone 3 has this room unit already/,
    ],
    [
      '[[zone]]\nnumber = 3\nactuators = { board = "here", channels = "0,31" }\n[[zone]]\nnumber = 4\nactuators = { board = "here", channels = "31" }\n',
      /Zone 4: actuators: zone 3 has channel 31 already/,
    ],
    ['[[zone]]\nnumber = 3\nsetpont = "21"\n', /Zone 3: there is no setting “setpont”/],
    ['[[zone]]\nnumber = 3\nunit = "16"\n', /no path/],
    ['[[zone]]\nnumber = 3\nunit = "here"\n', /no path/],
    ['[[zone]]\nnumber = 3\nweek = "mon 06:15-07:00 20"\n', /half hour|range/],
    ['[[zone]]\nnumber = 3\nactuators = { board = "here", channels = "32" }\n', /no list of channels/],
    ...['1: 20 m', '42.5 m', '0: far'].map((lengths): [string, RegExp] => [
      `[[zone]]\nnumber = 3\nactuators = { board = "here", channels = "0,2", lengths = "${lengths}" }\n`,
      /Zone 3: actuators: lengths/,
    ]),
    ['[[group]]\nname = ""\n', /needs a name/],
    ['[[group]]\nname = "Up"\nzones = [48]\n', /0 to 47/],
    ['[[group]]\nname = "Up"\nzones = [1]\n[[group]]\nname = "Down"\nzones = [2, 1]\n', /zone 1 is in a group/],
    ['[[shared_week]]\nweek = "mon 22:00-24:00 1"\n', /Shared week 1: name: .*needs a name/],
    ['[[shared_week]]\nname = "A"\nweek = "mon 22:00-24:00 18.0"\n', /names levels alone/],
    ['[[shared_week]]\nname = "A"\nweek = "level 1 18.0"\n', /names levels alone/],
    ['[[shared_week]]\nname = "A"\nzones = [48]\n', /0 to 47/],
    ['[[shared_week]]\nname = "A"\nzones = [1]\n[[shared_week]]\nname = "B"\nzones = [1]\n', /zone 1 follows another/],
    ['[[shared_week]]\nname = "A"\n'.repeat(9), /at most 8/],
    ['[[board]]\npath = "1"\n', /length like/],
    ['[[board]]\npath = "1"\nmin_open = "1 m"\n[[board]]\npath = "1"\nmin_open = "2 m"\n', /twice/],
    ['[[unit]]\nco2 = "5"\n', /Unit 1: path: .*no path/],
    ['[[unit]]\npath = "2,1"\ntemperature = "5.01"\n', /unit 2,1: temperature: at most 5 °C either way/],
    ['[[unit]]\npath = "1"\npressure = "-51 hPa"\n', /pressure: at most 50 hPa/],
    ['[[board]]\npath = "1"\nmin_open = "1 m"\n[[unit]]\npath = "1"\n', /a coordinator in the file too/],
    ['[[unit]]\npath = "1"\nlight = "5"\n', /no setting “light”/],
    ['[[unit]]\npath = "1"\n[[unit]]\npath = "1"\n', /twice/],
  ];
  for (const [text, error] of cases) {
    const read = readBackup(text);
    assert.ok('error' in read, text);
    assert.match(read.error, error, text);
  }
});

test('what no two zones share is only a unit and a channel of one board', () => {
  const { zones } = config(
    '[[zone]]\nnumber = 0\nunit = "none"\nactuators = { board = "here", channels = "0" }\n' +
      '[[zone]]\nnumber = 1\nunit = "none"\nactuators = { board = "1", channels = "0" }\n',
  );
  assert.equal(zones.length, 2);
});

test('a room that an older backup names as Manual keeps Normal all week, its levels kept', () => {
  const zone = (mode: string) =>
    `[[zone]]\nnumber = 3\nweek = "level 1 18.0\\nmon 06:30-08:00 1\\n"\n${mode}setpoint = "21.0 °C"\n`;
  const [painted] = config(zone('')).zones;
  const [auto] = config(zone('mode = "auto"\n')).zones;
  const [manual] = config(zone('mode = "manual"\n')).zones;
  assert.ok(painted && auto && manual);
  assert.ok(painted.week.cells.some((level) => level === 1));
  assert.deepEqual(auto, painted, 'as without it');
  assert.ok(manual.week.cells.every((level) => level === 0));
  assert.deepEqual([manual.week.levels, manual.settings], [painted.week.levels, { normal: 21 }]);
  assert.ok(!writeBackup(config(zone('mode = "manual"\n'))).includes('mode'), 'never written');
  const off = readBackup(zone('mode = "off"\n'));
  assert.match('error' in off ? off.error : '', /neither auto nor manual/);
});

test('an older backup’s say on ∞ at the wall is read past', () => {
  const read = config('[[zone]]\nnumber = 3\nhold = "2h"\nforever = "on"\n');
  assert.deepEqual(read.zones[0]?.settings, { wall_hold: 7200 });
});

test('port 0 is MQTT’s own, as it is on the bus', () => {
  assert.equal(config('[network]\nroot = true\nmqtt_port = 0\n').network.port, null);
});

test('zones are the same whatever the order of their settings', () => {
  const [a, b, c] = config(
    '[[zone]]\nnumber = 1\nmin = "16"\nmax = "20"\n[[zone]]\nnumber = 2\nmax = "20"\nmin = "16"\n[[zone]]\nnumber = 3\nunit = "none"\n',
  ).zones;
  assert.ok(a && b && c);
  assert.ok(sameZone(a, { ...b, number: 1 }));
  assert.ok(!sameZone(a, b));
  assert.ok(!sameZone(c, { number: 3, name: '', week: c.week, settings: {} }), 'none is set, and not the default');
});
