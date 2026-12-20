// What the page asks of the root on its feed (`heatbus_node::admin::feed`): a room's everyday control, the
// setpoint, a hold, the normal temperature, the mode. Each is a flat JSON object with a `type`, the zone's number
// and an `id`, which the root's `result` repeats; done means taken, and what it changed comes with the zone's next
// message, once its room unit has it.
//
// A `Wish` is one value being changed by hand: shown at once, sent once the hand rests, and kept until the feed
// shows it. Plain TypeScript with its effects passed in, and a Svelte store: `$wish` is its `WishState`.

/** What the page asks for. */
export type Command =
  /** What the zone heats to now, °C: for good as at the wall, or, while a hold runs, that hold at this value. */
  | { type: 'setpoint'; zone: number; value: number }
  /** Hold `value` °C for `minutes`. */
  | { type: 'hold'; zone: number; value: number; minutes: number }
  /** End the hold running. */
  | { type: 'end_hold'; zone: number }
  /** The zone's normal temperature, its manual setpoint, °C. */
  | { type: 'normal'; zone: number; value: number }
  | { type: 'mode'; zone: number; mode: 'auto' | 'manual' };

/** How an ask ended. */
export type Outcome =
  /** The root took it. */
  | { kind: 'done' }
  /** The root refused it; `reason` is its name for why (`Refused::name`). */
  | { kind: 'refused'; reason: string }
  /** No answer: the feed is not open, or ended or stayed silent before the result came. */
  | { kind: 'lost' };

/** The step of a setpoint's buttons, °C: the wall's detent. */
export const STEP = 0.5;
/** The lengths a hold is offered for, in minutes. */
export const HOLDS = [60, 120, 240, 480] as const;

/** `value` rounded to 0.1 °C, the root's resolution. */
function tenth(value: number): number {
  return Math.round(value * 10) / 10;
}

/** The message for `command` under `id`, as the root reads it. */
export function encode(id: number, command: Command): string {
  const value = 'value' in command ? { value: tenth(command.value) } : {};
  return JSON.stringify({ ...command, ...value, id });
}

/** `value` moved by `steps` of `STEP` onto the half degree, within `min` to `max`. */
export function stepped(value: number, steps: number, min: number, max: number): number {
  const moved = steps > 0 ? Math.floor(value / STEP + 1e-6) + steps : Math.ceil(value / STEP - 1e-6) + steps;
  return Math.min(max, Math.max(min, tenth(moved * STEP)));
}

/** Why an ask was not done, in words. */
export function outcomeWords(outcome: Exclude<Outcome, { kind: 'done' }>): string {
  if (outcome.kind === 'lost') return 'No answer from the root. Not set.';
  switch (outcome.reason) {
    case 'no_unit':
      return 'This room has no unit to take it.';
    case 'unknown_zone':
      return 'The root knows no such room.';
    case 'invalid_payload':
      return 'The root does not take that value.';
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
  #state: WishState<T> = { wanted: null, error: null };
  #actual: T | null = null;
  #sent = false;
  #cancel: (() => void) | null = null;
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

  /** The value as the feed tells it: a wish sent and seen is over. */
  actual(value: T | null): void {
    this.#actual = value;
    if (this.#sent && this.#state.wanted !== null && this.#state.wanted === value) this.#end(null);
  }

  /** The user chose `value`. */
  set(value: T): void {
    this.#cancel?.();
    this.#generation += 1;
    this.#sent = false;
    this.#set({ wanted: value, error: null });
    this.#cancel = this.#effects.after(this.#restMs, () => void this.#send(value));
  }

  /** Forget the wish and its timers: the view is going. */
  drop(): void {
    this.#generation += 1;
    this.#end(null);
  }

  async #send(value: T): Promise<void> {
    this.#cancel = null;
    // Back where it was: nothing to ask.
    if (value === this.#actual) {
      this.#end(null);
      return;
    }
    const generation = this.#generation;
    const outcome = await this.#effects.send(value);
    if (generation !== this.#generation) return;
    if (outcome.kind !== 'done') {
      this.#end(outcomeWords(outcome));
      return;
    }
    this.#sent = true;
    if (value === this.#actual) {
      this.#end(null);
      return;
    }
    this.#cancel = this.#effects.after(SEEN_MS, () => {
      this.#end('Taken by the root, but not seen in the room yet.');
    });
  }

  #end(error: string | null): void {
    this.#cancel?.();
    this.#cancel = null;
    this.#sent = false;
    this.#set({ wanted: null, error });
  }

  #set(state: WishState<T>): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
