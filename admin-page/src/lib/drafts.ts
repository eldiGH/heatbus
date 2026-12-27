// The page's drafts (`lib/draft.ts`, `lib/week.ts`, `lib/layout.ts`), kept above the views: one left unsaved is still
// there when its page is opened again, until the page is closed or logged out of. They are fed here, each time the
// feed tells something, so a draft learns of a change made elsewhere, and a save still under way ends as it should,
// also while its page is not shown. `$drafts` is the pages with something unsaved on them.

import { type BoardForm, Holds, boardForm, boardSettings } from './board.ts';
import type { Command, Outcome } from './control.ts';
import { Draft, type DraftEffects } from './draft.ts';
import { deviceName, zoneName } from './format.ts';
import { type Layout, LayoutEditor } from './layout.ts';
import { type ManifoldForm, manifoldCommands, manifoldForm, manifoldTaken } from './manifold.ts';
import type { ActuatorType, Board, Glass, Offsets, TimeZone } from './messages.ts';
import { type MqttForm, mqttForm, mqttSettings, takenMqtt } from './mqtt.ts';
import { ntpCommand } from './network.ts';
import { type PlaceForm, placeForm, placeSettings } from './place.ts';
import { type Route, href } from './route.ts';
import type { Arrival, SignEffects } from './said.ts';
import { type RoomForm, roomForm, roomTaken, zoneSettings } from './settings.ts';
import { type SharedShape, changedLevels, followed, levelsCommand, sameShape, saveShared, shapeOf } from './shared.ts';
import { type House, hops, zoneOf } from './tree.ts';
import { unitSettings } from './unit.ts';
import { ROOM_WEEK, WeekEditor, levelValue, weekCommand } from './week.ts';

/** What the drafts do in the world. */
export interface DraftsEffects {
  /** Ask the root for a command (`Link.ask`). */
  ask(command: Command): Promise<Outcome>;
  /** Wait until what was set is at the bottom of the tree (`Link.reached`). */
  reached(): Promise<boolean>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after: (ms: number, f: () => void) => () => void;
}

/** A form being edited, with what the page keeps it by. */
interface Kept<E> {
  editor: E;
  /** The page it is on. */
  route: Route;
  /** Tell it what the feed says; `live`, whether the feed is open. */
  feed(house: House, live: boolean): void;
  /** Whether it holds something unsaved, and whether it is just being saved. */
  state: { changed: boolean; saving: boolean };
  /** Stop listening to it. */
  drop(): void;
}

/** What any of the editors is to the page. */
interface Editor<S> {
  subscribe(run: (state: S) => void): () => void;
}

const SETTINGS: Route = { view: 'settings' };

/** The devices that `paths` are reached through, themselves included. */
function through(paths: readonly (string | null)[]): string[] {
  return paths.flatMap((path) => {
    const h = path === null ? null : hops(path);
    return h ? h.map((_, i) => h.slice(0, i + 1).join('-')) : [];
  });
}

/** What a setting is for: a zone by its number, a device by its path, or every device where `null`. */
type Target = number | string | null;

/** How what was set for `target` fared; `reached`, whether nothing is on its way. */
export function arrival(house: House, target: Target, reached: boolean): Arrival {
  const of = typeof target === 'number' ? house.zones.get(target) : null;
  // Of the whole house, the rooms' units too: one that never answered is no device.
  const units = [...house.zones.values()].map(({ unit }) => unit);
  const all = () => [...house.devices.keys(), ...through(units)];
  const paths = typeof target === 'string' ? through([target]) : of ? through([of.unit, of.board]) : all();
  // A device the root does not hold has not answered since the root started.
  const silent = paths.find((path) => house.devices.get(path)?.stale ?? true);
  if (silent !== undefined) {
    const device = house.devices.get(silent);
    const room = zoneOf(house.zones, silent);
    // On the room's own page its name says nothing, and may be what was just changed.
    const unit = of?.unit === silent ? 'The room unit' : room && `${zoneName(room)}’s room unit`;
    const name = unit ?? (device ? deviceName(device, room) : 'A device');
    return { kind: 'waits', why: `Saved. ${name} does not answer: it gets this once it does.` };
  }
  return reached ? { kind: 'there' } : { kind: 'waits', why: 'Saved, but not seen on every device yet.' };
}

/** The page's drafts, by the form each is of. */
export class Drafts {
  readonly #effects: DraftsEffects;
  readonly #kept = new Map<string, Kept<unknown>>();
  #house: House | null = null;
  #live = false;
  #unsaved: readonly Route[] = [];
  /** The signs that wait for a silent device, by what they are of. */
  #waiting: { target: Target; resolve: () => void }[] = [];
  readonly #listeners = new Set<(unsaved: readonly Route[]) => void>();

  constructor(effects: DraftsEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change, with the pages that have something unsaved. */
  subscribe(run: (unsaved: readonly Route[]) => void): () => void {
    this.#listeners.add(run);
    run(this.#unsaved);
    return () => this.#listeners.delete(run);
  }

  /** What the feed says. */
  feed(house: House, live: boolean): void {
    if (house === this.#house && live === this.#live) return;
    this.#house = house;
    this.#live = live;
    for (const [key, kept] of this.#kept) {
      // Its room or device is no more: nothing is left to save it to.
      if (live && house.confirming === null && !shown(house, kept.route)) this.#forget(key);
      else kept.feed(house, live);
    }
    if (live && house.confirming === null) this.#answered(house);
    this.#tell();
  }

  /** The page of `route` is no longer shown: only what is unsaved on it is kept. */
  leave(route: Route): void {
    for (const [key, { route: on, state }] of this.#kept) {
      if (href(on) === href(route) && !state.changed && !state.saving) this.#forget(key);
    }
  }

  /** Forget everything: the page was logged out of. */
  clear(): void {
    for (const key of [...this.#kept.keys()]) this.#forget(key);
    this.#house = null;
    this.#live = false;
    this.#waiting = [];
    this.#tell();
  }

  /** The settings of room `zone`. */
  room(zone: number): Draft<RoomForm> {
    return this.#form(`room-${zone}`, { view: 'room', zone }, ({ zones }) => zones.get(zone), roomForm, {
      taken: roomTaken,
      write: (change) => this.#effects.ask(zoneSettings(zone, change)),
      ...this.#arrive(zone),
    });
  }

  /** The unit of room `zone`. */
  place(zone: number): Draft<PlaceForm> {
    return this.#form(`place-${zone}`, { view: 'room', zone }, ({ zones }) => zones.get(zone), placeForm, {
      taken: (form) => form,
      write: (change) => this.#effects.ask(placeSettings(zone, change)),
      ...this.#arrive(zone),
    });
  }

  /** The week of room `zone`. */
  week(zone: number): WeekEditor {
    return this.#keep(`week-${zone}`, { view: 'room', zone }, () => {
      const editor = new WeekEditor(
        {
          after: this.#effects.after,
          read: () => this.#effects.ask({ type: 'read_week', zone }),
          write: (week, saved) => {
            // Its temperatures alone, where no half hour was changed: the room stays on the week it has, a shared one
            // or its own, also where that is another since this page was told. A level new in a room on its own week
            // goes with the week as shown: the root may hold half hours of it, which applied Normal until now.
            const levels = changedLevels(saved, week);
            const follows = followed(this.#house?.weeks ?? null, zone) !== null;
            const alone =
              week.cells.join('') === saved.cells.join('') &&
              (follows || [...levels.keys()].every((level) => levelValue(saved, level) !== null));
            return this.#effects.ask(alone ? levelsCommand(zone, levels) : weekCommand(zone, week));
          },
          ...this.#arrive(zone),
        },
        ROOM_WEEK,
      );
      return {
        editor,
        // Only what is new: a week whose reading failed is not read again at every message.
        feed: changes(
          ({ zones }, live) => [zones.get(zone)?.week ?? null, live] satisfies [number | null, boolean],
          (week, live) => {
            editor.feed(week, live);
          },
        ),
        state: ({ draft, busy }) => ({ changed: draft !== null, saving: busy === 'saving' }),
      };
    });
  }

  /** The week that rooms share at place `at`. A room that follows it and has no temperature for a new level of it is
   * given one with the save (`saveShared`). */
  sharedWeek(at: number): WeekEditor<SharedShape> {
    const arrive = this.#arrive(null);
    return this.#keep(`shared-week-${at}`, { view: 'week', week: at }, () => {
      const editor = new WeekEditor<SharedShape>(
        {
          after: this.#effects.after,
          read: () => this.#effects.ask({ type: 'read_shared_week', week: at }),
          write: (week) => {
            const rooms = this.#house?.weeks?.[at]?.rooms.flatMap((zone) => this.#house?.zones.get(zone) ?? []);
            return saveShared((command) => this.#effects.ask(command), at, week, rooms ?? []);
          },
          ...arrive,
          // With no room on it, it goes nowhere.
          arrive: async () => {
            const rooms = this.#house?.weeks?.[at]?.rooms.length ?? 0;
            return (rooms > 0 ? await arrive.arrive?.() : undefined) ?? { kind: 'there' };
          },
        },
        {
          of: (outcome) => shapeOf(outcome, this.#house?.weeks?.[at]?.name ?? ''),
          same: sameShape,
        },
      );
      return {
        editor,
        feed: changes(
          ({ weeks }, live) => {
            const week = weeks?.[at] ?? null;
            // Its name is told and not read, and is as much a part of it.
            return [week && `${week.shape} ${week.name}`, live] satisfies [string | null, boolean];
          },
          (version, live) => {
            editor.feed(version, live);
          },
        ),
        state: ({ draft, busy }) => ({ changed: draft !== null, saving: busy === 'saving' }),
      };
    });
  }

  /** What the ports of the coordinator at `path` do; saved once it shows them itself. */
  board(path: string): Draft<BoardForm> {
    const holds = new Holds<BoardForm>({ after: this.#effects.after });
    const form = (board: Board) => {
      const told = boardForm(board);
      holds.feed(told);
      return told;
    };
    return this.#form(`board-${path}`, { view: 'device', path }, ({ boards }) => boards.get(path), form, {
      taken: (form) => form,
      write: async (change) => holds.seen(change, await this.#effects.ask(boardSettings(path, change))),
    });
  }

  /** The calibration offsets of the room unit at `path`; saved once it shows them itself. */
  calibration(path: string): Draft<Offsets> {
    const holds = new Holds<Offsets>({ after: this.#effects.after });
    const form = (offsets: Offsets) => {
      holds.feed(offsets);
      return offsets;
    };
    const told = ({ devices }: House) => devices.get(path)?.unit?.offsets;
    return this.#form(`calibration-${path}`, { view: 'device', path }, told, form, {
      taken: (form) => form,
      write: async (change) => holds.seen(change, await this.#effects.ask(unitSettings(path, change))),
    });
  }

  /**
   * The manifold of the coordinator at `path`. A save is several messages, and what the feed tells between them is a
   * half of it: the draft is told only once all is seen, or what there is where one failed, so that it keeps the rest.
   */
  manifold(path: string): Draft<ManifoldForm> {
    return this.#keep(`manifold-${path}`, { view: 'device', path }, () => {
      const holds = new Holds<ManifoldForm>({ after: this.#effects.after });
      let told: ManifoldForm | null = null;
      let saving = false;
      const editor = new Draft<ManifoldForm>({
        after: this.#effects.after,
        taken: manifoldTaken,
        write: async (change) => {
          const commands = this.#house && manifoldCommands(this.#house, path, change);
          if (commands === null) return { kind: 'lost' };
          saving = true;
          const outcome = await holds.seen(change, await this.#all(commands));
          saving = false;
          if (told) editor.feed(told);
          return outcome;
        },
        ...this.#arrive(path),
      });
      return {
        editor,
        // As text, to be told anew only where something in it is another.
        feed: changes(
          (house): [string] => [JSON.stringify(manifoldForm(house, path))],
          (text) => {
            const form = JSON.parse(text) as ManifoldForm | null;
            if (form === null) return;
            told = form;
            holds.feed(form);
            if (!saving) editor.feed(form);
          },
        ),
        state: ({ changed, saving }) => ({ changed, saving }),
      };
    });
  }

  /** Ask for `commands` one after another, up to the first that is not done. */
  async #all(commands: readonly Command[]): Promise<Outcome> {
    for (const command of commands) {
      const outcome = await this.#effects.ask(command);
      if (outcome.kind !== 'done') return outcome;
    }
    return { kind: 'done' };
  }

  /** What every room unit's glass shows. */
  glass(): Draft<Glass> {
    return this.#form(
      'glass',
      SETTINGS,
      ({ glass }) => glass,
      (glass) => glass,
      {
        taken: (form) => form,
        write: (change) => this.#effects.ask({ type: 'house_settings', ...change }),
        ...this.#arrive(null),
      },
    );
  }

  /** Which way the house's actuators work. */
  actuators(): Draft<{ actuator_type: ActuatorType }> {
    const form = (type: ActuatorType) => ({ actuator_type: type });
    return this.#form('actuators', SETTINGS, ({ actuators }) => actuators, form, {
      taken: (form) => form,
      write: (change) => this.#effects.ask({ type: 'house_settings', ...change }),
      ...this.#arrive(null),
    });
  }

  /** The house's time zone. */
  timeZone(): Draft<TimeZone> {
    return this.#form(
      'time-zone',
      SETTINGS,
      ({ timeZone }) => timeZone,
      (zone) => zone,
      {
        taken: (form) => form,
        write: (change) => this.#effects.ask({ type: 'house_settings', ...change }),
        ...this.#arrive(null),
      },
    );
  }

  /** The root's time server. */
  ntp(): Draft<{ ntp: string }> {
    return this.#form(
      'ntp',
      SETTINGS,
      ({ network }) => network,
      (network) => ({ ntp: network.ntp ?? '' }),
      {
        taken: ({ ntp }) => ({ ntp: ntp.trim() }),
        write: ({ ntp }) => this.#effects.ask(ntpCommand(ntp ?? '')),
      },
    );
  }

  /** The root's MQTT broker. */
  mqtt(): Draft<MqttForm> {
    return this.#form('mqtt', SETTINGS, ({ mqtt }) => mqtt, mqttForm, {
      taken: takenMqtt,
      write: (change) => this.#effects.ask(mqttSettings(change)),
    });
  }

  /** The rooms' groups. */
  groups(): LayoutEditor {
    return this.#keep('groups', SETTINGS, () => {
      const editor = new LayoutEditor({
        after: this.#effects.after,
        write: (layout) => this.#effects.ask({ type: 'layout', layout }),
      });
      return {
        editor,
        // Until the feed's first pass is over, not every room is told: a group would seem to lose the others.
        feed: changes(
          ({ layout, zones, confirming }) =>
            confirming === null
              ? ([layout, [...zones.keys()].sort((a, b) => a - b).join()] satisfies [Layout | null, string])
              : null,
          (layout, zones) => {
            if (layout) editor.feed(layout, new Set(zones === '' ? [] : zones.split(',').map(Number)));
          },
        ),
        state: ({ draft, saving }) => ({ changed: draft !== null, saving }),
      };
    });
  }

  /** Waits for what was set for `target` to come where it goes. */
  #arrive(target: Target): Pick<SignEffects, 'arrive' | 'back'> {
    return {
      arrive: async () => {
        const reached = await this.#effects.reached();
        return this.#house ? arrival(this.#house, target, reached) : { kind: 'there' };
      },
      back: () =>
        new Promise((resolve) => {
          this.#waiting.push({ target, resolve });
        }),
    };
  }

  /** Let those go on that wait for a device to answer, where none is silent any more. */
  #answered(house: House): void {
    const waiting = this.#waiting;
    this.#waiting = [];
    for (const wait of waiting) {
      if (arrival(house, wait.target, true).kind === 'there') wait.resolve();
      else this.#waiting.push(wait);
    }
  }

  /**
   * The draft kept as `key`, or a new one: of the form that `form` makes of what `source` finds in the house. It is
   * fed only as that is told anew: for up to a second after a save the house still holds what was before.
   */
  #form<S, T extends object>(
    key: string,
    route: Route,
    source: (house: House) => S | null | undefined,
    form: (told: S) => T | null,
    effects: Omit<DraftEffects<T>, 'after'>,
  ): Draft<T> {
    return this.#keep(key, route, () => {
      const editor = new Draft<T>({ after: this.#effects.after, ...effects });
      return {
        editor,
        feed: changes(
          (house): [S | null | undefined] => [source(house)],
          (told) => {
            const shown = told === null || told === undefined ? null : form(told);
            if (shown) editor.feed(shown);
          },
        ),
        state: ({ changed, saving }) => ({ changed, saving }),
      };
    });
  }

  /** The editor kept as `key`, or the one `make` makes. */
  #keep<S, E extends Editor<S>>(
    key: string,
    route: Route,
    make: () => {
      editor: E & Editor<S>;
      feed: Kept<E>['feed'];
      state: (state: S) => Kept<E>['state'];
    },
  ): E {
    const before = this.#kept.get(key);
    // A key is one form's alone, and so of one type.
    if (before) return before.editor as E;
    const { editor, feed, state } = make();
    const kept: Kept<E> = { editor, route, feed, state: { changed: false, saving: false }, drop: () => undefined };
    this.#kept.set(key, kept);
    kept.drop = editor.subscribe((now) => {
      kept.state = state(now);
      this.#tell();
    });
    if (this.#house) feed(this.#house, this.#live);
    return editor;
  }

  #forget(key: string): void {
    this.#kept.get(key)?.drop();
    this.#kept.delete(key);
  }

  /** Tell which pages have something unsaved, where that changed. */
  #tell(): void {
    const routes = new Map<string, Route>();
    for (const { route, state } of this.#kept.values()) if (state.changed) routes.set(href(route), route);
    const before = this.#unsaved.map(href);
    if (before.length === routes.size && before.every((page) => routes.has(page))) return;
    this.#unsaved = [...routes.values()];
    for (const run of this.#listeners) run(this.#unsaved);
  }
}

/** Calls `run` with what `pick` finds in the house, only where a part of that is another than the last time. */
function changes<P extends unknown[]>(
  pick: (house: House, live: boolean) => P | null,
  run: (...parts: P) => void,
): (house: House, live: boolean) => void {
  let last: P | null = null;
  return (house, live) => {
    const parts = pick(house, live);
    if (parts === null || (last !== null && parts.every((part, i) => part === last?.[i]))) return;
    last = parts;
    run(...parts);
  };
}

/** Whether the house still has what `route` is the page of. */
function shown(house: House, route: Route): boolean {
  if (route.view === 'room') return house.zones.has(route.zone);
  if (route.view === 'week') return house.weeks === null || (house.weeks[route.week] ?? null) !== null;
  return route.view !== 'device' || house.devices.has(route.path);
}

/** What the page of `route` is called where another says that something on it is unsaved. */
export function pageName(house: House, route: Route): string {
  if (route.view === 'room') {
    const zone = house.zones.get(route.zone);
    return zone ? zoneName(zone) : `Zone ${route.zone + 1}`;
  }
  if (route.view === 'device') {
    const device = house.devices.get(route.path);
    return device ? deviceName(device, zoneOf(house.zones, route.path)) : route.path;
  }
  if (route.view === 'week') return house.weeks?.[route.week]?.name ?? 'A shared week';
  return 'Settings';
}
