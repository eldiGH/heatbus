// What the page says of something it set (docs/notes/admin-page.md, "What was set, said"): the root took it and it is
// on its way down to the devices; it is there; or it waits for a device that does not answer. The same signs for
// every control (`views/Said.svelte`), so that each one means the same everywhere.

/** How long "Saved" and "Set" are said, ms. */
export const SAID_MS = 4000;

/** How what the root took fared on its way down. */
export type Arrival =
  /** Every device it is for has it. */
  | { kind: 'there' }
  /** One has it later, or is not known to have it: `why`. */
  | { kind: 'waits'; why: string };

/** What is said of the last thing set; `null` for nothing. */
export type Sign = { kind: 'way' } | Arrival | null;

/** What the signs do in the world. */
export interface SignEffects {
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
  /** Wait for what the root just took to come where it goes. Without it, the root is where it goes. */
  arrive?: (() => Promise<Arrival>) | undefined;
  /** Wait until what did not answer does, so that `arrive` is worth another wait. */
  back?: (() => Promise<void>) | undefined;
}

/** What is said of one form's saves, one after another. */
export class Signs {
  readonly #effects: SignEffects;
  readonly #show: (sign: Sign) => void;
  /** Counts the saves: an arrival counts only for the last. */
  #generation = 0;
  #cancel: (() => void) | null = null;
  #shown: Sign = null;

  /** `show` is given each sign as it changes. */
  constructor(effects: SignEffects, show: (sign: Sign) => void) {
    this.#effects = effects;
    this.#show = show;
  }

  /** The root took it. */
  async taken(): Promise<void> {
    this.clear();
    const generation = this.#generation;
    if (this.#effects.arrive) {
      this.#set({ kind: 'way' });
      for (;;) {
        const arrival = await this.#effects.arrive();
        if (generation !== this.#generation) return;
        this.#set(arrival);
        if (arrival.kind === 'there') break;
        // What still waits stays said until it is there, or the next change.
        if (!this.#effects.back) return;
        await this.#effects.back();
        if (generation !== this.#generation) return;
      }
    } else {
      this.#set({ kind: 'there' });
    }
    this.#cancel = this.#effects.after(SAID_MS, () => {
      this.#cancel = null;
      this.#set(null);
    });
  }

  /** Say nothing more of it: something else is being set. */
  clear(): void {
    this.#generation += 1;
    this.#cancel?.();
    this.#cancel = null;
    this.#set(null);
  }

  #set(sign: Sign): void {
    if (sign === this.#shown) return;
    this.#shown = sign;
    this.#show(sign);
  }
}
