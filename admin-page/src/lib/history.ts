// What a device's page says of its past (docs/notes/admin-page.md, "The rest of a room unit's page"): when it last
// started, its last error, and how its line holds; and its restart from the page, which is asked once and then waited
// for. Plain TypeScript with its effects passed in; `$restart` is a `RestartState`.

import { type Command, type Outcome, outcomeWords } from './control.ts';
import type { Crash, Device } from './messages.ts';
import { span } from './time.ts';

/** For how long a device has run, in words: since it started on the root's clock, now `rootNow`; `null` where either
 * is not known, and for a silent one, of which nobody knows whether it still runs. */
export function runningWords(device: Device, rootNow: number | null): string | null {
  if (device.started === null || rootNow === null || device.stale) return null;
  return `Running for ${span(Math.max(0, rootNow - device.started))}`;
}

/** What each error was, by its code's name (`ErrorCode`). */
const CODES: Readonly<Record<string, string>> = {
  sensor_fault: 'A sensor stopped answering',
  nvm_fault: 'Its settings could not be kept',
  supply_low: 'Its supply voltage was low',
  bus_frame: 'Garbled data on its line',
  port_link: 'A device on one of its ports stopped answering',
  port_incompatible: 'A device on one of its ports has firmware it cannot work with',
  update_failed: 'A firmware update failed at or below it',
  safe_mode: 'It kept restarting, and started in safe mode',
  sensor_wrong: 'Its thermometer read wrong',
};

/** A device's last error, in words; one this page does not know by its name. `null` for none since its start. */
export function lastErrorWords(device: Device): string | null {
  const code = device.lastError?.code;
  return code === undefined ? null : (CODES[code] ?? code.replaceAll('_', ' '));
}

/** The most starts a device counts since a crash, and the longest run it tells, in seconds: that or more. */
const MOST_STARTS = 255;
const LONGEST_RUN_S = 65_535;

/** `value` as eight hex digits, as `GET /place/` and `heatbus-release place` take a crash's place. */
export function hex(value: number): string {
  return value.toString(16).padStart(8, '0');
}

/** What a device's last crash was, in words: where it panicked, `file` being its source file's path once the root
 * has named it, `null` until then or where the root's image holds none of that hash. */
export function crashWords(crash: Crash, file: string | null): string {
  switch (crash.kind) {
    case 'panic':
      return file === null
        ? `It stopped itself at line ${crash.line} of the file ${hex(crash.place)}`
        : `It stopped itself at ${file}, line ${crash.line}`;
    case 'fault':
      return `The processor faulted at address 0x${hex(crash.place)}`;
    case 'hang':
      return 'Its watchdog reset it, and it kept no record of where';
  }
}

/** When a device's last crash was, in words: how many starts ago, on which firmware, after how long a run. */
export function crashWhen(crash: Crash): string {
  const ago =
    crash.starts <= 1
      ? 'Before its last start'
      : `${crash.starts >= MOST_STARTS ? `${MOST_STARTS} or more` : crash.starts} starts ago`;
  const on = crash.version === null ? '' : `, on ${crash.version}`;
  const ran = crash.ran >= LONGEST_RUN_S ? '18 h or more' : span(crash.ran * 1000);
  return `${ago}${on}, after running for ${ran}`;
}

/** The source files' paths the root names by their hash (`GET /place/`): each asked for once, as the root reads its
 * whole image to answer. */
export class Sources {
  readonly #named = new Map<number, Promise<string | null>>();
  readonly #get: (path: string) => Promise<string | null | undefined>;

  /** `get` answers a path of the root's with its text, `null` where the root has none, `undefined` where it did
   * not answer. */
  constructor(get: (path: string) => Promise<string | null | undefined>) {
    this.#get = get;
  }

  /** The path of hash `place`; `null` where the root's image holds none, which is kept too, or where the root did
   * not answer, which is asked again the next time. */
  name(place: number): Promise<string | null> {
    const known = this.#named.get(place);
    if (known) return known;
    const answer = this.#get(`/place/${hex(place)}`).catch(() => undefined);
    const asked = answer.then((path) => path ?? null);
    this.#named.set(place, asked);
    void answer.then((path) => {
      if (path === undefined) this.#named.delete(place);
    });
    return asked;
  }
}

/** The most failed polls a coordinator counts for a port (`failed_polls_1_2`): that many or more. */
const MOST_FAILED = 255;

/** How a device's line holds, in words: how many polls of it failed since the coordinator above it started; `null`
 * where that is not known, as for the root, which nothing polls. */
export function failedWords(failed: number | null): string | null {
  if (failed === null) return null;
  if (failed === 0) return 'None';
  return failed >= MOST_FAILED ? `${MOST_FAILED} or more` : String(failed);
}

/** How long a restart asked for is waited for, ms: a room unit two coordinators down is back, and read, within. */
export const RESTART_MS = 90_000;
/** How long "Restarted" is said, ms. */
const DONE_MS = 4000;
/** How long it is said that a restart was asked and cannot be seen, ms. */
const UNSEEN_MS = 10_000;

/** Where a device's restart stands. */
export interface RestartState {
  /** Nothing asked; asked whether to; the root is being asked; the device is waited for; it started anew; it was
   * asked to, and whether it did cannot be seen: the root, whose clock is not set. */
  phase: 'idle' | 'confirming' | 'asking' | 'waiting' | 'done' | 'unseen';
  /** Why the last one failed, until the next. */
  error: string | null;
}

/** What the feed tells of a device's starts (`Device`): when the last was, by the root's clock, and how many of its
 * restarts the root saw, which it knows without a clock, but not of itself. */
export type Starts = Pick<Device, 'started' | 'restarts'>;

/** What a restart does in the world. */
export interface RestartEffects {
  /** Ask the root for a command (`Link.ask`). */
  ask(command: Command): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** One device's restart, asked from its page. */
export class Restart {
  readonly #effects: RestartEffects;
  readonly #path: string;
  #state: RestartState = { phase: 'idle', error: null };
  /** The device's starts as the feed last told. */
  #starts: Starts = { started: null, restarts: null };
  /** The same as the restart was asked; `null` while none is waited for. */
  #before: Starts | null = null;
  #cancel: (() => void) | null = null;
  readonly #listeners = new Set<(state: RestartState) => void>();

  constructor(path: string, effects: RestartEffects) {
    this.#path = path;
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: RestartState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** The feed tells the device's starts. */
  feed({ started, restarts }: Starts): void {
    this.#starts = { started, restarts };
    const before = this.#before;
    if (this.#state.phase !== 'waiting' || before === null) return;
    // A restart counted, or a start later than the one before: it is back. Some slack for the latter, as the same
    // start is told a second or two apart.
    const counted = restarts !== null && before.restarts !== null && restarts !== before.restarts;
    const later = started !== null && before.started !== null && started > before.started + 5000;
    if (counted || later) this.#end('done');
  }

  /** Ask whether to, or take that back. */
  confirm(asking: boolean): void {
    if (this.#state.phase === 'idle' && asking) this.#set({ phase: 'confirming', error: null });
    else if (this.#state.phase === 'confirming' && !asking) this.#set({ phase: 'idle' });
  }

  /** Restart it. */
  async restart(): Promise<void> {
    if (this.#state.phase !== 'confirming') return;
    const before = this.#starts;
    this.#set({ phase: 'asking', error: null });
    const outcome = await this.#effects.ask({ type: 'restart', path: this.#path });
    if (outcome.kind !== 'done') {
      this.#set({ phase: 'idle', error: outcomeWords(outcome) });
      return;
    }
    if (before.started === null && before.restarts === null) {
      // A start told later would be the clock's news, not the device's.
      this.#end('unseen');
      return;
    }
    this.#before = before;
    this.#set({ phase: 'waiting' });
    this.#cancel = this.#effects.after(RESTART_MS, () => {
      this.#cancel = null;
      this.#before = null;
      this.#set({ phase: 'idle', error: 'It was asked to restart, but shows no new start.' });
    });
    // It may be back already where the feed was faster than the result.
    this.feed(this.#starts);
  }

  /** Stop waiting: the page is left. */
  drop(): void {
    this.#cancel?.();
    this.#cancel = null;
  }

  #end(phase: 'done' | 'unseen'): void {
    this.drop();
    this.#before = null;
    this.#set({ phase });
    this.#cancel = this.#effects.after(phase === 'done' ? DONE_MS : UNSEEN_MS, () => {
      this.#cancel = null;
      this.#set({ phase: 'idle' });
    });
  }

  #set(state: Partial<RestartState>): void {
    this.#state = { ...this.#state, ...state };
    for (const run of this.#listeners) run(this.#state);
  }
}
