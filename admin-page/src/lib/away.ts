// A page nobody looks at closes its feed: the root serves two connections, and an app left open on a phone would hold
// one for good. Hidden for a minute, the page gives its connection back; shown, it opens the feed again.

/** How long the page is hidden before its feed closes. */
export const AWAY_MS = 60_000;

/** What being away does in the world. */
export interface AwayEffects {
  /** Whether the page needs its feed though nobody looks: a release being sent, a backup restored. */
  needed: () => boolean;
  /** Close the feed. */
  close: () => void;
  /** Open it again. */
  open: () => void;
  /** Run `f` in `ms`; the returned function cancels it. */
  after: (ms: number, f: () => void) => () => void;
}

/** Whether somebody looks at the page, and its feed closed where nobody does. */
export class Away {
  readonly #effects: AwayEffects;
  #cancel: (() => void) | null = null;
  #closed = false;

  constructor(effects: AwayEffects) {
    this.#effects = effects;
  }

  /** The page is hidden, or was opened so. */
  hidden(): void {
    if (this.#cancel || this.#closed) return;
    this.#cancel = this.#effects.after(AWAY_MS, () => {
      this.#cancel = null;
      if (this.#effects.needed()) {
        this.hidden();
        return;
      }
      this.#closed = true;
      this.#effects.close();
    });
  }

  /** The page is shown; whether its feed had been closed, and is opened now. */
  shown(): boolean {
    this.#cancel?.();
    this.#cancel = null;
    if (!this.#closed) return false;
    this.#closed = false;
    this.#effects.open();
    return true;
  }
}
