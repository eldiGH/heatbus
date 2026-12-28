import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { type Config, noZone, readBackup, writeBackup } from './backup.ts';
import { base64 } from './base64.ts';
import { type Command, type Outcome, encode } from './control.ts';
import { decodeLayout } from './layout.ts';
import { type Board, type Offsets, type PortMode, type UnitState, channelsIn, lengthsOf } from './messages.ts';
import { Backups, stepsTo } from './restore.ts';
import { SHARED_WEEKS, followCommand } from './shared.ts';
import { device } from './testing.ts';
import { EMPTY, type House } from './tree.ts';
import { HOUSE, type Value, type Values, ZONE } from './values.ts';
import { BLANK, type Week, decodeWeek, painted, sameWeek, withLevel } from './week.ts';

const SHARED = readFileSync(new URL('../../../tools/heatbus/tests/data/house.toml', import.meta.url), 'utf8');

const LEVELS = ['level_1', 'level_2', 'level_3', 'level_4', 'level_5', 'level_6', 'level_7'] as const;

/** The page a certificate is read in. */
const CA_PAGE = 480;

function config(text: string): Config {
  const read = readBackup(text);
  assert.ok('config' in read, 'error' in read ? read.error : '');
  return read.config;
}

/** A root that nothing was set on, but its ports. */
function blank(): Config {
  return config('[network]\nroot = true\nwifi = "own"\n[ports.3]\nmode = "uplink_slave"\n');
}

/** A root that answers as `heatbus_node::admin::feed` does, holding a configuration. */
class Root {
  held: Config;
  /** What it was sent that sets something, in order. */
  sent: Command[] = [];
  /** How an ask is answered where not as usual. */
  answers: (command: Command, dry: boolean) => Outcome | null = () => null;
  /** The coordinators below that answer. */
  readonly boards: Map<string, number | null>;
  /** The room units that answer, each with its offsets that are not 0; `null` for one that tells none. */
  readonly units: Map<string, Values | null>;
  /** What those of them with a name are called. */
  readonly names: Map<string, string>;
  saved: { name: string; text: string }[] = [];
  errors: string[] = [];
  readonly backups: Backups;

  constructor(held: Config, boards: [string, number | null][] = [...held.boards]) {
    this.held = held;
    this.boards = new Map(boards);
    this.units = new Map(held.units);
    this.names = new Map(held.names);
    this.backups = new Backups({
      ask: (command, dry = false) => Promise.resolve(this.#answer(command, dry)),
      house: () => this.#house(),
      save: (name, text) => this.saved.push({ name, text }),
      after: (_, f) => {
        queueMicrotask(f);
      },
      now: () => new Date(2026, 11, 21, 9, 5),
    });
  }

  #house(): House {
    const board = (path: string, ports: (PortMode | null)[], minOpen: number | null): [string, Board] => [
      path,
      {
        type: 'board',
        path,
        ports,
        takes: { room_unit: 0, uplink_slave: 0, uplink_master: 0, actuator_out: 0 },
        uplink: null,
        minOpen,
      },
    ];
    const ports = [1, 2, 3].map((port) => this.held.ports.get(port) ?? 'unconfigured');
    return {
      ...EMPTY,
      layout: this.held.groups,
      weeks: Array.from({ length: SHARED_WEEKS }, (_, i) => {
        const week = this.held.shared?.find(({ at }) => at === i);
        return week ? { name: week.name, shape: 0, rooms: week.zones } : null;
      }),
      boards: new Map([
        board('root', ports, this.held.minOpen),
        ...[...this.boards].map(([path, metres]) => board(path, [], metres)),
      ]),
      devices: new Map(
        [
          device('root', { kind: 'coordinator', errors: this.errors, name: this.held.name || null }),
          ...[...this.boards.keys()].map((path) =>
            device(path, { kind: 'coordinator', name: this.names.get(path) ?? null }),
          ),
          ...[...this.units].map(([path, offsets]) =>
            device(path, { unit: { ...UNTOLD, offsets: offsets && { ...NO_OFFSETS, ...offsets } } }),
          ),
        ].map((d) => [d.path, d]),
      ),
    };
  }

  #answer(command: Command, dry: boolean): Outcome {
    // What it cannot hold in one message it never sees.
    assert.ok(encode(2 ** 32, command, dry).length <= 1432, command.type);
    const answer = this.answers(command, dry);
    if (answer) return answer;
    const { network, zones, house } = this.held;
    // eslint-disable-next-line @typescript-eslint/switch-exhaustiveness-check -- every other one sets something
    switch (command.type) {
      case 'read_house':
        return { kind: 'done', told: { set: house } };
      case 'read_network':
        return {
          kind: 'done',
          told: { root: network.root, wifi: network.wifi, ntp: network.ntp, frame: network.frame },
        };
      case 'read_mqtt': {
        const { mqtt, port, tls, check, commands, user, prefix } = network;
        return { kind: 'done', told: { host: mqtt, port, tls, check, commands, user, prefix } };
      }
      case 'read_ca':
        return { kind: 'done', told: { ca: base64(network.ca.slice(command.place, command.place + CA_PAGE)) } };
      case 'read_week': {
        const zone = zones.find(({ number }) => number === command.zone);
        const week = zone?.week ?? BLANK;
        return { kind: 'done', cells: week.cells.join(''), levels: week.levels };
      }
      case 'read_shared_week': {
        const week = this.held.shared?.find(({ at }) => at === command.week);
        return week ? { kind: 'done', cells: week.cells.join('') } : { kind: 'refused', reason: 'invalid_payload' };
      }
      case 'read_zone': {
        const zone = zones.find(({ number }) => number >= command.zone);
        if (!zone) return { kind: 'done', told: { zone: null } };
        const { number, name, unit, loops, settings } = zone;
        const set = {
          ...settings,
          ...(unit === undefined ? {} : { unit }),
          ...(loops
            ? {
                board: loops.board,
                channels: loops.channels,
                channels_nc: loops.nc,
                channels_no: loops.no,
                lengths: channelsIn(loops.channels).map((channel) => loops.lengths.get(channel) ?? null),
              }
            : {}),
        };
        const week = !sameWeek(zone.week, BLANK);
        return { kind: 'done', told: { zone: number, name, week, set } };
      }
      default:
        // A name is the root's to keep, for a place: the coordinator there need not answer.
        if (
          'path' in command &&
          command.path !== 'root' &&
          !this.boards.has(command.path) &&
          !this.units.has(command.path) &&
          Object.keys(command).some((member) => !['type', 'path', 'name'].includes(member))
        ) {
          return { kind: 'refused', reason: 'unreachable' };
        }
        if (!dry) {
          this.sent.push(command);
          this.#set(command);
        }
        return { kind: 'done' };
    }
  }

  #set(command: Command): void {
    const text = (data = '') => new TextDecoder().decode(Uint8Array.from(atob(data), (c) => c.charCodeAt(0)));
    const given = command as unknown as Record<string, Value | null>;
    const values = (members: readonly string[]) =>
      Object.fromEntries(
        members.flatMap((member) => {
          const value = given[member];
          return value === undefined || value === null || value === 'default' ? [] : [[member, value]];
        }),
      );
    const zone = (number: number) => this.held.zones.find((z) => z.number === number) ?? noZone(number);
    const put = (number: number, change: object) => {
      const others = this.held.zones.filter((z) => z.number !== number);
      const zones = [...others, { ...zone(number), ...change }].sort((a, b) => a.number - b.number);
      // A zone with nothing set is none.
      this.held = {
        ...this.held,
        zones: zones.filter((z) => writeBackup({ ...EMPTIED, zones: [z] }).includes('\n', 21)),
      };
    };
    const follows = (number: number) => this.held.shared?.find(({ zones }) => zones.includes(number))?.at ?? null;
    const shape = (at: number) => {
      const week = this.held.shared?.find((week) => week.at === at);
      assert.ok(week, `no shared week at ${at}`);
      return week.cells;
    };
    const follow = (number: number, to: number | null) => {
      const without = (zones: readonly number[]) => zones.filter((k) => k !== number);
      const shared = (this.held.shared ?? []).map((week) => ({
        ...week,
        zones: [...without(week.zones), ...(week.at === to ? [number] : [])].sort((a, b) => a - b),
      }));
      this.held = { ...this.held, shared };
    };
    const network = (change: Partial<Config['network']>) => {
      this.held = { ...this.held, network: { ...this.held.network, ...change } };
    };
    // eslint-disable-next-line @typescript-eslint/switch-exhaustiveness-check -- a restore sends no other
    switch (command.type) {
      case 'house_settings':
        this.held = { ...this.held, house: values(HOUSE.map(({ member }) => member)) };
        break;
      case 'zone_settings': {
        const { zone: number, name, unit, board, channels = 0, channels_nc: nc = 0, channels_no: no = 0 } = command;
        const lengths = (command.lengths ?? '')
          .split(' ')
          .filter(Boolean)
          .map((length) => Number(length) || null);
        const { week } = zone(number);
        this.held = { ...this.held, zones: this.held.zones.filter((z) => z.number !== number) };
        put(number, {
          week,
          name: text(name).replaceAll('\0', ''),
          settings: values(ZONE.map(({ member }) => member)),
          ...(unit === 'default' || unit === undefined ? {} : { unit }),
          ...(board === 'default' || board === undefined
            ? {}
            : { loops: { board, channels, nc, no, lengths: lengthsOf(channels, lengths) ?? new Map() } }),
        });
        break;
      }
      case 'week': {
        const week = decodeWeek(
          command.cells,
          LEVELS.map((level) => command[level] ?? null),
        );
        assert.ok(week);
        put(command.zone, { week });
        // Another than the shared one's: its own.
        const at = follows(command.zone);
        if (at !== null && command.cells !== shape(at).join('')) follow(command.zone, null);
        break;
      }
      case 'follow': {
        const { week: at, zone: number } = command;
        follow(number, at);
        const own = zone(number).week;
        const levels = LEVELS.map((level, i) =>
          command[level] === undefined ? (own.levels[i] ?? null) : command[level],
        );
        const cells = at === null ? own.cells : shape(at);
        put(number, { week: decodeWeek(cells.join(''), levels) });
        break;
      }
      case 'shared_week': {
        const { week: at, cells = '' } = command;
        const name = text(command.name).replaceAll('\0', '');
        const before = this.held.shared?.find((week) => week.at === at);
        const zones = before?.zones ?? [];
        const others = this.held.shared?.filter((week) => week.at !== at) ?? [];
        const week = { at, name, cells: Array.from(cells, Number), zones };
        this.held = {
          ...this.held,
          shared: (name === '' ? others : [...others, week]).sort((a, b) => a.at - b.at),
        };
        if (name !== '') for (const k of zones) put(k, { week: decodeWeek(cells, zone(k).week.levels) });
        break;
      }
      case 'layout':
        this.held = { ...this.held, groups: decodeLayout(command.layout) ?? [] };
        break;
      case 'ntp':
        network({ ntp: text(command.server) });
        break;
      case 'admin_frame':
        network({ frame: text(command.frame) });
        break;
      case 'mqtt_ca':
        network({ ca: Uint8Array.from(atob(command.ca), (c) => c.charCodeAt(0)) });
        break;
      case 'mqtt_settings': {
        const { host, user, prefix, password, port, tls, check, commands } = command;
        assert.equal(password, undefined, 'no password is touched');
        network({
          ...(port === undefined ? {} : { port }),
          ...(tls === undefined ? {} : { tls }),
          ...(check === undefined ? {} : { check }),
          ...(commands === undefined ? {} : { commands }),
          ...(host === undefined ? {} : { mqtt: text(host) }),
          ...(user === undefined ? {} : { user: text(user) }),
          ...(prefix === undefined ? {} : { prefix: text(prefix) }),
        });
        break;
      }
      case 'board_settings': {
        const { path, min_open } = command;
        const given = Object.entries(command).filter(([member]) => member.startsWith('cal_'));
        if (given.length > 0) {
          const offsets = { ...this.units.get(path), ...Object.fromEntries(given) };
          this.units.set(path, Object.fromEntries(Object.entries(offsets).filter(([, value]) => value !== 0)));
          break;
        }
        const metres = min_open === 'default' ? 0 : min_open;
        const name = command.name === undefined ? undefined : text(command.name).replaceAll('\0', '');
        if (path !== 'root') {
          if (metres !== undefined) this.boards.set(path, metres);
          else assert.ok(name !== undefined, 'a name or a length');
          if (name !== undefined && name !== '') this.names.set(path, name);
          else if (name === '') this.names.delete(path);
          break;
        }
        const ports = new Map(this.held.ports);
        for (const port of [1, 2, 3]) {
          const mode = command[`port_${port}`];
          if (mode) ports.set(port, mode);
        }
        this.held = { ...this.held, ports, minOpen: metres ?? this.held.minOpen, name: name ?? this.held.name };
        break;
      }
      default:
        assert.fail(`a restore never sends ${command.type}`);
    }
  }

  async choose(text: string) {
    await this.backups.choose('house.toml', new Blob([text]));
    const { state } = this.backups;
    assert.ok(state.kind === 'chosen', this.failure);
    return state.preview;
  }

  get failure(): string {
    const { state } = this.backups;
    return state.kind === 'failed' ? state.reason : `not failed but ${state.kind}`;
  }
}

/** A room unit that tells nothing of itself, and the offsets of one that has none. */
const UNTOLD: UnitState = { supply: null, chip: null, sensorsOk: null, fitted: null, healthy: null, offsets: null };
const NO_OFFSETS: Offsets = { cal_temp: 0, cal_rh: 0, cal_co2: 0, cal_pressure: 0 };

const EMPTIED: Config = {
  ...config('[network]\nroot = true\n'),
  network: { ...config('[network]\nroot = true\n').network, root: null },
};

test('a backup is the tool’s file, dated, with every zone, week and coordinator', async () => {
  const root = new Root(config(SHARED));
  await root.backups.save();
  assert.deepEqual(root.backups.state, { kind: 'saved', file: 'heatbus-2026-12-21.toml', notes: [] });
  assert.deepEqual(root.saved, [
    { name: 'heatbus-2026-12-21.toml', text: `# heatbus configuration, 2026-12-21 09:05\n${SHARED}` },
  ]);
  assert.deepEqual(root.sent, []);
});

test('a coordinator that does not tell its length is said to be missing from the file', async () => {
  const root = new Root(config(SHARED), [
    ['1', 12],
    ['2-1', null],
  ]);
  await root.backups.save();
  const { state } = root.backups;
  assert.ok(state.kind === 'saved');
  assert.match(state.notes.join(), /^Poddasze did not tell/);
  assert.ok(!root.saved[0]?.text.includes('path = "2,1"'));
});

test('a restore makes a root what the file says, but its Wi-Fi', async () => {
  const root = new Root(blank(), [
    ['1', 5],
    ['2-1', 5],
  ]);
  root.units.set('1-1', { cal_temp: 0.5 }).set('3', { cal_temp: 1, cal_co2: -40 });
  // Something of its own that the file has not.
  root.held = {
    ...root.held,
    minOpen: 7,
    zones: [{ ...noZone(6), name: 'Office', settings: { min: 18 }, unit: '2' }],
  };
  const preview = await root.choose(SHARED);
  assert.deepEqual(preview.rooms, ['Living room', 'Zone 4', 'Attic "north"']);
  assert.deepEqual(preview.cleared, ['Office']);
  assert.match(preview.notes.join('\n'), /Wi-Fi is “home "2"”.*\n.*password under MQTT/);
  assert.deepEqual(root.sent, [], 'nothing is set before it is wanted');
  await root.backups.restore();
  assert.deepEqual(root.backups.state, { kind: 'restored', notes: [] }, root.failure);
  const wanted = config(SHARED);
  assert.deepEqual([...root.boards], [...wanted.boards]);
  assert.deepEqual([...root.names], [...wanted.names]);
  assert.deepEqual([...root.units], [...wanted.units]);
  assert.deepEqual(
    root.sent.slice(-2),
    [
      { type: 'board_settings', path: '1-1', cal_temp: 0 },
      { type: 'board_settings', path: '3', cal_temp: -0.35, cal_rh: 1.5, cal_pressure: -5 },
    ],
    'what differs, and what the file has none of ended',
  );
  const network = { ...wanted.network, wifi: 'own' };
  const { boards, names, units } = wanted;
  assert.equal(writeBackup({ ...root.held, boards, names, units }), writeBackup({ ...wanted, network }));
  // Once more, there is nothing left to do.
  assert.equal((await root.choose(SHARED)).changes, 0);
});

test('only what differs is sent, and what is set but not in the file goes back to its default', () => {
  const held = config(SHARED);
  assert.deepEqual(stepsTo(held, held), []);
  const [living, ...others] = held.zones;
  assert.ok(living);
  const settings = Object.fromEntries(Object.entries(living.settings).filter(([key]) => key !== 'max'));
  const wanted = { ...held, zones: [{ ...living, settings }, ...others], minOpen: 0, house: {} };
  const steps = stepsTo(held, wanted);
  assert.deepEqual(
    steps.map(({ what }) => what),
    ['the house’s settings', 'Living room', 'the root’s name, ports and least open length'],
  );
  const zone = steps[1]?.command as unknown as Record<string, unknown>;
  assert.deepEqual([zone.max, zone.min, zone.unit, zone.lengths], ['default', 16, '1', '42.5 20']);
  assert.deepEqual(steps[2]?.command, { type: 'board_settings', path: 'root', min_open: 'default' });
  // A coordinator's name is the file's: another where it differs, none where the file has none for it.
  const none = 'A'.repeat(32);
  const renamed = stepsTo(held, { ...held, name: '', names: new Map([['1', 'Parter']]) });
  assert.deepEqual(
    renamed.map(({ command }) => command),
    [
      { type: 'board_settings', path: 'root', name: none },
      { type: 'board_settings', path: '1', name: `${btoa('Parter')}${none.slice(8)}` },
      { type: 'board_settings', path: '2-1', name: none },
    ],
  );
});

/** `week` with its Monday morning on `level`. */
function monday(week: Week, level: number): Week {
  return painted(week, 0, 12, 16, level);
}

/** A house with the weeks "A", its Monday morning on level 1, and "B", on level 2, at places 0 and 3; zones 2 and 5
 * follow A, zone 6 B, each with levels 1 and 2. */
function sharing(): Config {
  const own = withLevel(withLevel(BLANK, 1, 18), 2, 23);
  const [a, b] = [monday(own, 1), monday(own, 2)];
  return {
    ...blank(),
    shared: [
      { at: 0, name: 'A', cells: a.cells, zones: [2, 5] },
      { at: 3, name: 'B', cells: b.cells, zones: [6] },
    ],
    zones: [
      { ...noZone(2), week: a },
      { ...noZone(5), week: a },
      { ...noZone(6), week: b },
    ],
  };
}

test('weeks that rooms share are restored with their rooms, whatever the root held', async () => {
  const wanted = sharing();
  const others: Config[] = [
    { ...wanted, shared: [], zones: [] },
    // The places the other way round, and the rooms on the other.
    {
      ...wanted,
      shared: (wanted.shared ?? [])
        .map((week) => ({ ...week, at: 3 - week.at, zones: week.at === 0 ? [6, 7] : [5] }))
        .reverse(),
      zones: [...wanted.zones.slice(1), { ...noZone(7), week: monday(withLevel(BLANK, 1, 19), 1) }],
    },
    wanted,
  ];
  for (const held of others) {
    const root = new Root(held);
    await root.choose(writeBackup(wanted));
    await root.backups.restore();
    assert.deepEqual(root.backups.state, { kind: 'restored', notes: [] }, root.failure);
    assert.equal(writeBackup(root.held), writeBackup(wanted));
    assert.equal((await root.choose(writeBackup(wanted))).changes, 0);
  }
});

test('a room whose shared week changes place lets go before the weeks change', () => {
  const held = sharing();
  const [a, b] = held.shared ?? [];
  assert.ok(a && b);
  const swapped = [
    { ...b, at: 0 },
    { ...a, at: 1 },
  ];
  const commands = stepsTo(held, { ...held, shared: swapped }).map(({ command }) => command);
  const first = commands.findIndex(({ type }) => type === 'shared_week');
  assert.deepEqual(
    commands.slice(0, first),
    [2, 5, 6].map((zone) => followCommand(zone, null)),
  );
});

test('the same shared weeks keep their places, and only what a room has otherwise is sent', () => {
  const held = sharing();
  const wanted = config(writeBackup(held));
  assert.deepEqual(
    wanted.shared?.map(({ at }) => at),
    [0, 1],
    'a file has no places',
  );
  assert.deepEqual(stepsTo(held, wanted), []);
  const zones = wanted.zones.map((zone) => (zone.number === 6 ? { ...zone, week: withLevel(zone.week, 2, 24) } : zone));
  const all = [18, 24, null, null, null, null, null];
  assert.deepEqual(
    stepsTo(held, { ...wanted, zones }).map(({ command }) => command),
    [followCommand(6, 3, new Map(all.map((value, i) => [i + 1, value])))],
  );
});

test('a file from before rooms shared weeks takes none away, and gives each room its week as its own', async () => {
  const held = sharing();
  const root = new Root(held);
  const preview = await root.choose(writeBackup({ ...held, shared: null }));
  assert.match(preview.notes.join('\n'), /from before rooms could share a week/);
  await root.backups.restore();
  assert.deepEqual(
    root.sent,
    [2, 5, 6].map((zone) => followCommand(zone, null)),
  );
  assert.deepEqual(
    root.held.shared,
    held.shared?.map((week) => ({ ...week, zones: [] })),
  );
  // One that says there are none takes them away.
  await root.choose(writeBackup({ ...held, shared: [] }));
  await root.backups.restore();
  assert.deepEqual(root.held.shared, []);
  assert.deepEqual(root.held.zones, held.zones);
});

test('a port the file does not name keeps its mode', () => {
  const held = config('[ports.1]\nmode = "room_unit"\n[ports.2]\nmode = "uplink_master"\n');
  const wanted = config('[ports.1]\nmode = "uplink_master"\n');
  assert.deepEqual(
    stepsTo(held, wanted).map(({ command }) => command),
    [{ type: 'board_settings', path: 'root', port_1: 'uplink_master' }],
  );
});

test('a file the root would not take changes nothing', async () => {
  const root = new Root(blank());
  root.answers = (command, dry) =>
    dry && command.type === 'zone_settings' && command.zone === 3
      ? { kind: 'refused', reason: 'invalid_payload' }
      : null;
  await root.backups.choose('x.toml', new Blob([SHARED]));
  assert.match(root.failure, /^Nothing was changed\. At Zone 4: .*out of its range/);
  await root.backups.choose('x.toml', new Blob(['[[zones]]\n']));
  assert.match(root.failure, /zones is nothing a backup has/);
  await root.backups.restore();
  assert.match(root.failure, /zones is nothing/, 'there is no file to restore');
  assert.deepEqual(root.sent, []);
});

test('a coordinator below that is away ends no restore, and is told', async () => {
  const root = new Root(blank(), [['1', 5]]);
  root.units.set('1-1', {}).set('3', {});
  const preview = await root.choose(SHARED);
  assert.match(preview.notes.join('\n'), /^Poddasze does not answer: its least open length is not restored/m);
  await root.backups.restore();
  const { state } = root.backups;
  assert.ok(state.kind === 'restored', root.failure);
  assert.equal(state.notes.length, 1);
  assert.equal(root.boards.get('1'), 0);
  // The review of 24.12.2026: its name went in the message with its length, and was lost with it.
  assert.equal(root.names.get('2-1'), 'Poddasze', 'the root keeps its place’s name all the same');
  assert.equal(root.boards.has('2-1'), false);
});

test('a room unit that is away, or that something else replaced, ends no restore, and is told', async () => {
  for (const reason of ['unreachable', 'invalid_payload'] as const) {
    const root = new Root(blank(), [
      ['1', 5],
      ['2-1', 5],
    ]);
    root.units.set('1-1', {});
    root.answers = (command) =>
      command.type === 'board_settings' && 'cal_temp' in command && command.path === '3'
        ? { kind: 'refused', reason }
        : null;
    const preview = await root.choose(SHARED);
    const told = /^The room unit on port 3 does not answer: its sensors’ calibration is not restored/m;
    assert.match(preview.notes.join('\n'), told);
    await root.backups.restore();
    const { state } = root.backups;
    assert.ok(state.kind === 'restored', root.failure);
    assert.match(state.notes.join('\n'), told);
  }
});

test('a room unit that does not tell its calibration is missing from the file; a file without units leaves theirs', async () => {
  const root = new Root(config(SHARED));
  root.units.set('1-1', null);
  await root.backups.save();
  const { state } = root.backups;
  assert.ok(state.kind === 'saved');
  assert.deepEqual(state.notes, [
    'The room unit on port 1, then port 1 did not tell its sensors’ calibration: it is not in the file.',
  ]);
  const held = config(SHARED);
  assert.deepEqual(stepsTo(held, { ...held, units: new Map() }), []);
});

test('an offset beyond the limit, from a unit on an older firmware, is left out of the file and said', async () => {
  const root = new Root(config(SHARED));
  root.units.set('1-1', { cal_temp: 7, cal_co2: 30 });
  await root.backups.save();
  const { state } = root.backups;
  assert.ok(state.kind === 'saved');
  assert.deepEqual(state.notes, [
    'The room unit on port 1, then port 1 has more temperature calibration (7.00 °C) than may be: it is not in the file. Set it anew.',
  ]);
  assert.deepEqual(config(root.saved[0]?.text ?? '').units.get('1-1'), { cal_co2: 30 }, 'a file that can be restored');
});

test('a root with no room for one more waits for the ones on their way', async () => {
  const root = new Root(config(SHARED));
  root.units.set('3', {});
  let n = 0;
  root.answers = (command, dry) =>
    command.type === 'board_settings' && !dry && n++ < 20 ? { kind: 'refused', reason: 'busy' } : null;
  await root.choose(SHARED);
  await root.backups.restore();
  assert.equal(root.backups.state.kind, 'restored', root.failure);
  assert.deepEqual([...root.units], [...config(SHARED).units]);
});

test('an answer lost or a busy root is asked again; one that stays silent stops it, and says so', async () => {
  const root = new Root(blank());
  let n = 0;
  const odd: Outcome[] = [{ kind: 'lost' }, { kind: 'refused', reason: 'busy' }];
  root.answers = () => odd[n++ % 3] ?? null;
  await root.choose(SHARED);
  await root.backups.restore();
  assert.equal(root.backups.state.kind, 'restored', root.failure);

  const silent = new Root(blank());
  await silent.choose(SHARED);
  silent.answers = (command, dry) => (command.type === 'layout' && !dry ? { kind: 'lost' } : null);
  await silent.backups.restore();
  assert.match(silent.failure, /^The restore stopped part way: choose the file again\. At the groups: No answer/);
});

test('an error nobody foresaw leaves the card usable', async () => {
  const root = new Root(blank());
  root.answers = () => {
    throw new TypeError('unforeseen');
  };
  await assert.rejects(root.backups.save(), TypeError);
  assert.match(root.failure, /went wrong/);
  root.answers = () => null;
  await root.backups.save();
  assert.equal(root.saved.length, 1);
});

test('a root in safe mode, or that told nothing yet, is neither read nor restored', async () => {
  const root = new Root(config(SHARED));
  root.errors = ['safe_mode'];
  await root.backups.save();
  assert.match(root.failure, /safe mode/);
  await root.backups.choose('x.toml', new Blob([SHARED]));
  assert.match(root.failure, /safe mode/);
  assert.deepEqual(root.saved, []);
});

test('a file from another coordinator is said to be one', async () => {
  const root = new Root(blank());
  const preview = await root.choose('[[zone]]\nnumber = 0\nname = "Hall"\n');
  assert.match(preview.notes.join(), /not from a root/);
  root.backups.cancel();
  assert.deepEqual(root.backups.state, { kind: 'idle' });
});
