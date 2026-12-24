// What a device's page says of its past (docs/notes/admin-page.md, "The rest of a room unit's page"): when it last
// started, its last error, and how its line holds; and its restart from the page, which is asked once and then waited
// for. Plain TypeScript with its effects passed in; `$restart` is a `RestartState`.

import { type Command, type Outcome, outcomeWords } from './control.ts';
import type { Device } from './messages.ts';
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
};

/** A device's last error, in words; one this page does not know by its name. `null` for none since its start. */
export function lastErrorWords(device: Device): string | null {
  const code = device.lastError?.code;
  return code === undefined ? null : (CODES[code] ?? code.replaceAll('_', ' '));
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
   * asked to, and whether it did cannot be seen, as the root's clock is not set. */
  phase: 'idle' | 'confirming' | 'asking' | 'waiting' | 'done' | 'unseen';
  /** Why the last one failed, until the next. */
  error: string | null;
}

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
  /** When the device started, as the feed last told; `null` where it does not know: the root's clock is not set. */
  #started: number | null = null;
  /** The same as the restart was asked; `null` while none is waited for. */
  #before: number | null = null;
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

  /** The feed tells when the device last started. */
  feed(started: number | null): void {
    this.#started = started;
    // A start later than the one before: it is back. Some slack, as the same start is told a second or two apart.
    const before = this.#before;
    if (this.#state.phase !== 'waiting' || started === null || before === null) return;
    if (started > before + 5000) this.#end('done');
  }

  /** Ask whether to, or take that back. */
  confirm(asking: boolean): void {
    if (this.#state.phase === 'idle' && asking) this.#set({ phase: 'confirming', error: null });
    else if (this.#state.phase === 'confirming' && !asking) this.#set({ phase: 'idle' });
  }

  /** Restart it. */
  async restart(): Promise<void> {
    if (this.#state.phase !== 'confirming') return;
    const before = this.#started;
    this.#set({ phase: 'asking', error: null });
    const outcome = await this.#effects.ask({ type: 'restart', path: this.#path });
    if (outcome.kind !== 'done') {
      this.#set({ phase: 'idle', error: outcomeWords(outcome) });
      return;
    }
    if (before === null) {
      // A start told later would be the clock's news, not the device's.
      this.#end('unseen');
      return;
    }
    this.#before = before;
    this.#set({ phase: 'waiting' });
    this.#cancel = this.#effects.after(RESTART_MS, () => {
      this.#cancel = null;
      this.#before = null;
      this.#set({ phase: 'idle', error: this.#unseen() });
    });
    // It may be back already where the feed was faster than the result.
    this.feed(this.#started);
  }

  /** What is said where no new start showed. A unit below another coordinator shows one only where it is some
   * 45 s after the start before (`heatbus_node::poll::started`). */
  #unseen(): string {
    const deep = this.#path.includes('-');
    const again = deep ? ' One restarted within the last minute may not show another.' : '';
    return `It was asked to restart, but shows no new start.${again}`;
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
