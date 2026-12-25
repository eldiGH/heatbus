// A coordinator's channel opened or closed by hand for 10 minutes, to see at the manifold which valve it moves
// (docs/notes/admin-page.md, "A channel tried by hand"). The board ends it by itself, so the page only asks, and waits
// until the board shows it. Plain TypeScript with its effects passed in; `$valves` is a `ValveTestState`.

import { type Command, type Outcome, outcomeWords } from './control.ts';
import type { Channel } from './messages.ts';

/** How long the board is waited for, ms: one two coordinators down is read every 10 s. */
export const SEEN_MS = 40_000;

/** What is asked of the board: a channel opened or closed, or `null` for none any more. */
export type Wanted = { channel: number; open: boolean } | null;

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

/** What `channels` show of a test: the channel, and whether it is open; `null` for none. */
export function testOf(channels: readonly Channel[]): Wanted {
  const channel = channels.findIndex((told) => told.test !== null);
  return channel < 0 ? null : { channel, open: channels[channel]?.valve !== 'closed' };
}

function same(a: Wanted, b: Wanted): boolean {
  return a?.channel === b?.channel && a?.open === b?.open;
}

/** The test of one coordinator's channels, asked from its page. */
export class ValveTest {
  readonly #path: string;
  readonly #effects: ValveTestEffects;
  #state: ValveTestState = { asked: undefined, error: null };
  /** What the board shows. */
  #shown: Wanted = null;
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

  /** Open or close a channel by hand, or end that. */
  async want(wanted: Wanted): Promise<void> {
    if (this.#state.asked !== undefined) return;
    this.#taken = false;
    this.#set({ asked: wanted, error: null });
    const type = 'channel_test';
    const outcome = await this.#effects.ask(
      wanted === null ? { type, path: this.#path, open: null } : { type, path: this.#path, ...wanted },
    );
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
    if (!this.#taken || asked === undefined || !same(asked, this.#shown)) return;
    this.drop();
    this.#set({ asked: undefined });
  }

  #set(state: Partial<ValveTestState>): void {
    this.#state = { ...this.#state, ...state };
    for (const run of this.#listeners) run(this.#state);
  }
}
