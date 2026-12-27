// What the page asks of the root on its feed (`heatbus_node::admin::feed`): a room's everyday control, the
// setpoint, a hold, the normal temperature; and its week, read and set whole (`lib/week.ts`), and settings (`lib/settings.ts`). Each is a flat JSON object with a `type`, the zone's number
// and an `id`, which the root's `result` repeats; done means taken, and what it changed comes with the zone's next
// message, once its room unit has it.
//
// A `Wish` is one value being changed by hand: shown at once, sent once the hand rests, and kept until the feed
// shows it. The feed tells of a change a second or two after the root took it, so a wish also keeps what the root
// was last asked for, and goes by that where it is the newer. Plain TypeScript with its effects passed in, and a Svelte store: `$wish` is its `WishState`.

import type { BoardSettings } from './board.ts';
import type { ActuatorType, Glass, TimeZone } from './messages.ts';
import type { MqttSettings } from './mqtt.ts';
import type { Nearby } from './nearby.ts';
import type { BackupCommand } from './restore.ts';
import { SAID_MS, type Sign } from './said.ts';
import type { ZoneSettings } from './settings.ts';

/** What the page asks for. */
export type Command =
  /** What the zone heats to now, °C: for good as at the wall, or, while a hold runs, that hold at this value. */
  | { type: 'setpoint'; zone: number; value: number }
  /** Hold `value` °C for `minutes`. */
  | { type: 'hold'; zone: number; value: number; minutes: number }
  /** End the hold running. */
  | { type: 'end_hold'; zone: number }
  /** Away: hold `value` °C in every room for `minutes`, or change the one that runs to that; and its end
   * (`lib/absence.ts`). */
  | { type: 'away'; value: number; minutes: number }
  | { type: 'end_away' }
  /** The zone's normal temperature, the first of its levels, °C. */
  | { type: 'normal'; zone: number; value: number }
  /** The zone's week: the result carries its `cells` and its `levels`. */
  | { type: 'read_week'; zone: number }
  /** Set the zone's whole week to `cells`, and each level beside Normal that is in use to its temperature in °C
   * (`lib/week.ts`, `weekCommand`). */
  | ({ type: 'week'; zone: number; cells: string } & Partial<Record<LevelMember, number>>)
  /** Have the zone follow the shared week at that place, or none, with the levels given (`lib/shared.ts`). */
  | ({ type: 'follow'; zone: number; week: number | null } & Partial<Record<LevelMember, number | null>>)
  /** Set the levels given, `null` to take one out of use, whatever week the zone has. */
  | ({ type: 'levels'; zone: number } & Partial<Record<LevelMember, number | null>>)
  /** The shared week at a place: the result carries its `cells`; and set it, its name in base64, or, with a name of
   * none and no `cells`, take it away. */
  | { type: 'read_shared_week'; week: number }
  | { type: 'shared_week'; week: number; name: string; cells?: string }
  /** Hold the rollout of a release, or let it run (`lib/updates.ts`). */
  | { type: 'rollout_pause'; pause: boolean }
  /** Lift a halted rollout: the devices that failed the image are offered it again. */
  | { type: 'rollout_retry' }
  /** Set the rooms' groups and their order (`lib/layout.ts`, `encodeLayout`). */
  | { type: 'layout'; layout: string }
  /** Set some of a room's settings (`lib/settings.ts`, `zoneSettings`). */
  | ZoneSettings
  /** Set some of the house's settings: what every room unit's glass shows, its actuators' type, its time zone. */
  | ({ type: 'house_settings' } & Partial<Glass & TimeZone & { actuator_type: ActuatorType }>)
  /** Set some of one coordinator's own settings (`lib/board.ts`, `boardSettings`), or of one room unit's calibration
   * offsets (`lib/unit.ts`, `unitSettings`). */
  | BoardSettings
  /** Restart the device at `path`; the root itself by `root`. */
  | { type: 'restart'; path: string }
  /** Open or close valves by hand for some minutes (`lib/valvetest.ts`): one actuator channel, from 0, of the
   * coordinator at `path`, or every loop of a room; or end what is tested on that coordinator. */
  | { type: 'valve_test'; path: string; channel: number; open: boolean; minutes: number }
  | { type: 'valve_test'; zone: number; open: boolean; minutes: number }
  | { type: 'valve_test'; path: string; open: null }
  /** Set the root's time server, or have it try another Wi-Fi (`lib/network.ts`); their texts in base64. */
  | { type: 'ntp'; server: string }
  | { type: 'try_wifi'; ssid: string; password: string }
  /** Set some of the MQTT broker's settings, or the owner's root certificate for it (`lib/mqtt.ts`). */
  | MqttSettings
  | { type: 'mqtt_ca'; ca: string }
  /** Search for the networks around the root, and read those found from `place` on (`lib/nearby.ts`). */
  | { type: 'wifi_scan' }
  | { type: 'wifi_nearby'; place: number }
  /** Drop the release being uploaded (`lib/upload.ts`). */
  | { type: 'release_stop' }
  /** Forget why the root's last release failed (`lib/updates.ts`): the owner has seen it. */
  | { type: 'release_seen' }
  /** Read what was set, for a backup, and set what a restore needs beside the rest (`lib/restore.ts`). */
  | BackupCommand;

/** The members of a `week` and a `follow` message that carry the levels beside Normal. */
export type LevelMember = 'level_1' | 'level_2' | 'level_3' | 'level_4' | 'level_5' | 'level_6' | 'level_7';

/** How an ask ended. */
export type Outcome =
  /** The root took it; `cells`, `levels` and `changed` are the week a `read_week` asked for (a
   * `read_shared_week` has `cells` alone), `networks` those a
   * `wifi_nearby` did, `told` what a backup's reads did. */
  | {
      kind: 'done';
      cells?: string;
      levels?: readonly unknown[];
      changed?: readonly unknown[];
      networks?: readonly Nearby[];
      told?: Readonly<Record<string, unknown>>;
    }
  /** The root refused it; `reason` is its name for why (`Refused::name`). */
  | { kind: 'refused'; reason: string }
  /** No answer: the feed is not open, or ended or stayed silent before the result came. */
  | { kind: 'lost' };

/** The step of a duty cycle's buttons, %: its loop opens and closes for a twentieth of the cycle at least
 * (`heatbus_node::regulate::DUTY_CYCLE`). */
export const SHARE_STEP = 5;

/** The step of a setpoint's buttons, °C: the wall's detent. */
export const STEP = 0.5;

/** `value` rounded to 0.1 °C, the root's resolution. */
function tenth(value: number): number {
  return Math.round(value * 10) / 10;
}

/** The message for `command` under `id`, as the root reads it; `dry` asks only whether it would be taken. */
export function encode(id: number, command: Command, dry = false): string {
  const value = 'value' in command ? { value: tenth(command.value) } : {};
  return JSON.stringify({ ...command, ...value, ...(dry ? { dry } : {}), id });
}

/** `value` moved by `steps` of `step`, a setpoint's half degree, onto a whole one, within `min` to `max`. */
export function stepped(value: number, steps: number, min: number, max: number, step = STEP): number {
  const moved = steps > 0 ? Math.floor(value / step + 1e-6) + steps : Math.ceil(value / step - 1e-6) + steps;
  return Math.min(max, Math.max(min, tenth(moved * step)));
}

/**
 * The value `text` says, typed by hand: a number with a point or a comma, rounded to a tenth, within `min` to `max`;
 * `null` for anything else.
 */
export function typed(text: string, min: number, max: number): number | null {
  if (!/^\s*\d{1,3}([.,]\d*)?\s*(°C?)?\s*$/.test(text)) return null;
  const value = tenth(parseFloat(text.replace(',', '.')));
  return value >= min && value <= max ? value : null;
}

/** Why an ask was not done, in words. */
export function outcomeWords(outcome: Exclude<Outcome, { kind: 'done' }>): string {
  if (outcome.kind === 'lost') return 'No answer from the root: it may not be set.';
  switch (outcome.reason) {
    case 'no_unit':
      return 'This room has no unit to take it.';
    case 'unknown_zone':
      return 'The root knows no such room.';
    case 'invalid_payload':
      return 'The root does not take that value.';
    case 'same_wifi':
      return 'The coordinator is on that Wi-Fi already, with that password.';
    case 'unreachable':
      return 'This device does not answer: its settings are its own, and wait for it.';
    case 'busy':
      return 'Earlier settings are still on their way down. Try again in a moment.';
    case 'no_clock':
      return 'The coordinator’s clock is not set yet, so it cannot tell when to end this.';
    case 'not_seen':
      return 'Sent, but the device does not show it: it may not be set.';
    case 'unknown_topic':
      return 'This root’s firmware cannot do that yet.';
    default:
      return `Refused: ${outcome.reason.replaceAll('_', ' ')}.`;
  }
}

/** Run `f` in `ms`, by the browser's timer; the returned function cancels it. */
export function after(ms: number, f: () => void): () => void {
  const id = setTimeout(f, ms);
  return () => {
    clearTimeout(id);
  };
}

/** How long after the last change a wish is sent, ms: a hand stepping through values sends only the last. */
export const REST_MS = 600;
/** How long a wish taken by the root waits to be seen on the feed, ms. */
export const SEEN_MS = 10_000;

/** What a wish shows. */
export interface WishState<T> {
  /** What was asked for and is not yet seen on the feed; `null` for nothing. */
  wanted: T | null;
  /** Why the last wish did not come true, until the next. */
  error: string | null;
  /** The last wish just came true: said for `SAID_MS`. */
  came: boolean;
}

/** What is said of a wish. */
export function wishSign({ wanted, came }: WishState<unknown>): Sign {
  if (wanted !== null) return { kind: 'way' };
  return came ? { kind: 'there' } : null;
}

/** What a wish does in the world. */
export interface WishEffects<T> {
  /** Ask the root for `value`. */
  send(value: T): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** One value being changed by hand. */
export class Wish<T> {
  readonly #effects: WishEffects<T>;
  readonly #restMs: number;
  #state: WishState<T> = { wanted: null, error: null, came: false };
  /** The value as the feed last told it. */
  #actual: T | null = null;
  /**
   * What the root holds that the feed has not shown yet: a value it was asked for, taken or still being answered;
   * `unknown` after an ask with no answer or one never seen; `null` where the feed is the latest there is.
   */
  #root: { value: T } | 'unknown' | null = null;
  /** The value waiting for the hand to rest, not sent yet. */
  #resting: { value: T } | null = null;
  /** Whether the wanted value is with the root and waits to be seen on the feed. */
  #waiting = false;
  #cancel: (() => void) | null = null;
  #cancelCame: (() => void) | null = null;
  /** Counts the wishes: an answer counts only for the last. */
  #generation = 0;
  readonly #listeners = new Set<(state: WishState<T>) => void>();

  /** A wish sent `restMs` after its last change. */
  constructor(effects: WishEffects<T>, restMs: number = REST_MS) {
    this.#effects = effects;
    this.#restMs = restMs;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: WishState<T>) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /**
   * The value as the feed tells it: a wish with the root and now seen is over. Only a value other than the last
   * is news: a zone's message comes again with every reading, its setpoint as old as before.
   */
  actual(value: T | null): void {
    if (value === this.#actual) return;
    this.#actual = value;
    if (this.#root !== null && this.#root !== 'unknown' && this.#root.value === value) this.#root = null;
    if (this.#waiting && this.#state.wanted !== null && this.#state.wanted === value) this.#end(null, true);
  }

  /** The user chose `value`. */
  set(value: T): void {
    this.#cancel?.();
    this.#generation += 1;
    this.#waiting = false;
    this.#resting = { value };
    this.#set({ wanted: value, error: null, came: false });
    this.#cancel = this.#effects.after(this.#restMs, () => {
      this.#cancel = null;
      this.#resting = null;
      if (this.#toSend(value)) void this.#send(value);
      else if (this.#root === null) this.#end(null);
      else this.#wait(value);
    });
  }

  /** The root was asked for `value` by other means (a hold carries its temperature): wait to see it, send nothing. */
  asked(value: T): void {
    this.#cancel?.();
    this.#cancel = null;
    this.#generation += 1;
    this.#resting = null;
    this.#root = { value };
    this.#set({ wanted: value, error: null, came: false });
    this.#wait(value);
  }

  /** The view is going: send a wish still resting at once, and tell nobody how it ends. */
  flush(): void {
    const resting = this.#resting;
    const send = resting !== null && this.#toSend(resting.value);
    this.drop();
    if (send) {
      this.#root = { value: resting.value };
      void this.#effects.send(resting.value);
    }
  }

  /** Forget the wish and its timers, unsent. What the root holds beyond the feed is then not known. */
  drop(): void {
    this.#generation += 1;
    if (this.#root !== null) this.#root = 'unknown';
    this.#end(null);
  }

  /** Whether `value` is other than what the root holds, as far as known: whether to ask for it. */
  #toSend(value: T): boolean {
    if (this.#root === 'unknown') return true;
    return value !== (this.#root === null ? this.#actual : this.#root.value);
  }

  async #send(value: T): Promise<void> {
    const generation = this.#generation;
    const before = this.#root;
    const asked = { value };
    this.#root = asked;
    const outcome = await this.#effects.send(value);
    // Where nothing was asked since: a refusal leaves the root as it was, no answer leaves it unknown.
    if (this.#root === asked && outcome.kind !== 'done') this.#root = outcome.kind === 'refused' ? before : 'unknown';
    if (generation !== this.#generation) return;
    if (outcome.kind === 'done') this.#wait(value);
    else this.#end(outcomeWords(outcome));
  }

  /**
   * The root has `value`: keep showing it until the feed does, for `SEEN_MS` at most. What the feed said before
   * the root was asked is no word on it: only where the feed is the latest there is does its value count at once.
   * The feed says nothing new where the room ends as it was, so the wait's end is no fault there.
   */
  #wait(value: T): void {
    if (this.#root === null && value === this.#actual) {
      this.#end(null, true);
      return;
    }
    this.#waiting = true;
    this.#cancel = this.#effects.after(SEEN_MS, () => {
      const seen = value === this.#actual;
      this.#root = seen ? null : 'unknown';
      this.#end(seen ? null : 'Taken by the root, but not seen in the room yet.', seen);
    });
  }

  /** The wish is over, for `error`, or because it `came` true. */
  #end(error: string | null, came = false): void {
    this.#cancel?.();
    this.#cancel = null;
    this.#waiting = false;
    this.#resting = null;
    this.#set({ wanted: null, error, came });
    if (!came) return;
    this.#cancelCame = this.#effects.after(SAID_MS, () => {
      this.#cancelCame = null;
      this.#set({ ...this.#state, came: false });
    });
  }

  #set(state: WishState<T>): void {
    this.#cancelCame?.();
    this.#cancelCame = null;
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}

/** What an act shows. */
export interface ActState<K> {
  /** Which was asked for and is not yet seen on the feed; `null` for none. */
  busy: K | null;
  /** Why the last did not happen, until the next. */
  error: string | null;
}

/**
 * Whether the feed shows an act done: `maybe` where it cannot tell it from what was before, which ends the wait
 * for it without a word and not at once.
 */
export type Seen = 'yes' | 'no' | 'maybe';

/** Things done by a press (a hold, the rollout's pause): each asked for once, then waited for on the feed. */
export class Act<K> {
  readonly #after: (ms: number, f: () => void) => () => void;
  #state: ActState<K> = { busy: null, error: null };
  /** How to tell that the one with the root was done. */
  #look: (() => Seen) | null = null;
  #cancel: (() => void) | null = null;
  readonly #listeners = new Set<(state: ActState<K>) => void>();

  constructor(after: (ms: number, f: () => void) => () => void) {
    this.#after = after;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: ActState<K>) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /**
   * Do `key` by `send`, and wait for the feed to show it, as `look` says; whether the root took it. Nothing while
   * another is under way.
   */
  async do(key: K, send: () => Promise<Outcome>, look: () => Seen): Promise<boolean> {
    if (this.#state.busy !== null) return false;
    this.#set({ busy: key, error: null });
    const outcome = await send();
    if (outcome.kind !== 'done') {
      this.#set({ busy: null, error: outcomeWords(outcome) });
      return false;
    }
    this.#look = look;
    this.#cancel = this.#after(SEEN_MS, () => {
      this.#end(look() === 'no' ? 'Taken by the root, but not seen yet.' : null);
    });
    this.told();
    return true;
  }

  /** The feed told something: look whether it shows the act done. */
  told(): void {
    if (this.#look?.() === 'yes') this.#end(null);
  }

  /** The view is going: tell nobody how it ends. */
  drop(): void {
    this.#listeners.clear();
    this.#cancel?.();
    this.#look = null;
  }

  #end(error: string | null): void {
    this.#cancel?.();
    this.#cancel = null;
    this.#look = null;
    this.#set({ busy: null, error });
  }

  #set(state: ActState<K>): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
