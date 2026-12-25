// Valves opened or closed by hand until a time, to see at the manifold which they are: one channel of a coordinator, or
// every loop of a room (docs/notes/admin-page.md, "Valves tried by hand"). The board ends it by itself, so the page only
// asks, and waits until the board shows it. Plain TypeScript with its effects passed in; `$valves` is a
// `ValveTestState`.

import { type Command, type Outcome, outcomeWords } from './control.ts';
import type { Channel } from './messages.ts';

/** How long the board is waited for, ms: one two coordinators down is read every 10 s. */
export const SEEN_MS = 40_000;

/** The lengths offered, in minutes; any other up to `MOST_MIN` is typed. */
export const LENGTHS = [10, 60] as const;
/** The longest a test runs, in minutes (`TEST_MAX_S` in `heatbus_node::outputs`). */
export const MOST_MIN = 480;

/** The minutes `text` says, whole ones from 1 to `MOST_MIN`; `null` for anything else. */
export function minutesOf(text: string): number | null {
  const minutes = /^\s*\d{1,3}\s*$/.test(text) ? Number(text) : 0;
  return minutes >= 1 && minutes <= MOST_MIN ? minutes : null;
}

/** What is tested: a channel, or every loop of a room. */
export type Target = { channel: number } | { zone: number };

/** What the board shows of a test, and until when. */
export interface Shown {
  target: Target;
  open: boolean;
  until: number | null;
}

/** What is asked of the board: valves opened or closed, or `null` for none any more. */
export type Wanted = { target: Target; open: boolean; minutes: number } | null;

/** Where it stands. */
export interface ValveTestState {
  /** What was asked and is not shown by the board yet; `undefined` while nothing is. */
  asked: Wanted | undefined;
  /** Why the last ask failed, until the next. */
  error: string | null;
}

/** What it does in the world. */
export interface ValveTestEffects {
  /** Ask the root for a command (`Link.ask`). */
  ask(command: Command): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** What `channels` show of a test; `null` for none. */
export function testOf(channels: readonly Channel[]): Shown | null {
  const channel = channels.findIndex((told) => told.test !== null);
  const told = channels[channel];
  if (!told?.test) return null;
  const { room, until } = told.test;
  const target = room && told.zone !== null ? { zone: told.zone } : { channel };
  return { target, open: told.valve !== 'closed', until };
}

/** Whether `a` and `b` are the same channel or room. */
export function sameTarget(a: Target, b: Target): boolean {
  return 'zone' in a ? 'zone' in b && a.zone === b.zone : 'channel' in b && a.channel === b.channel;
}

/** Whether `shown` is what `wanted` asks, where `before` was shown as it was asked: the same again has a new end. */
function shows(shown: Shown | null, wanted: Wanted, before: Shown | null): boolean {
  if (shown === null || wanted === null) return shown === wanted;
  const same = (test: Shown) => sameTarget(test.target, wanted.target) && test.open === wanted.open;
  return same(shown) && !(before !== null && same(before) && before.until === shown.until);
}

/** The command that asks the coordinator at `path` for `wanted`. */
function commandOf(path: string, wanted: Wanted): Command {
  const type = 'valve_test';
  if (wanted === null) return { type, path, open: null };
  const { target, open, minutes } = wanted;
  return 'zone' in target ? { type, ...target, open, minutes } : { type, path, ...target, open, minutes };
}

/** The test of one coordinator's valves, asked from its page or a room's. */
export class ValveTest {
  readonly #path: string;
  readonly #effects: ValveTestEffects;
  #state: ValveTestState = { asked: undefined, error: null };
  /** What the board shows, and what it showed as the last was asked. */
  #shown: Shown | null = null;
  #before: Shown | null = null;
  /** Whether the root took what was asked: what the feed says before that is no word on it. */
  #taken = false;
  #cancel: (() => void) | null = null;
  readonly #listeners = new Set<(state: ValveTestState) => void>();

  constructor(path: string, effects: ValveTestEffects) {
    this.#path = path;
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: ValveTestState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** The feed tells the board's channels. */
  feed(channels: readonly Channel[]): void {
    this.#shown = testOf(channels);
    this.#look();
  }

  /** Open or close valves by hand, or end that. */
  async want(wanted: Wanted): Promise<void> {
    if (this.#state.asked !== undefined) return;
    this.#taken = false;
    this.#before = this.#shown;
    this.#set({ asked: wanted, error: null });
    const outcome = await this.#effects.ask(commandOf(this.#path, wanted));
    if (outcome.kind !== 'done') {
      this.#set({ asked: undefined, error: outcomeWords(outcome) });
      return;
    }
    this.#taken = true;
    this.#cancel = this.#effects.after(SEEN_MS, () => {
      this.#cancel = null;
      this.#set({ asked: undefined, error: outcomeWords({ kind: 'refused', reason: 'not_seen' }) });
    });
    // The feed may have been faster than the result.
    this.#look();
  }

  /** Stop waiting: the page is left. What was asked runs on, and ends by itself. */
  drop(): void {
    this.#cancel?.();
    this.#cancel = null;
  }

  #look(): void {
    const { asked } = this.#state;
    if (!this.#taken || asked === undefined || !shows(this.#shown, asked, this.#before)) return;
    this.drop();
    this.#set({ asked: undefined });
  }

  #set(state: Partial<ValveTestState>): void {
    this.#state = { ...this.#state, ...state };
    for (const run of this.#listeners) run(this.#state);
  }
}
