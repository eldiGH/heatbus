// The page renewed after an update. A page left open goes on with the script it was loaded with, while the root, back
// from its restart, serves the new release's: the feed's `hello` names the files of the page it serves, and a page
// loaded from others loads itself again. Not under something unsaved or under way, nor twice for the same page, which
// would go on for ever where a reload does not bring it: then it says so (`$renewal`), and the reload is a button's.

/** How often the root is asked for its page before this one is kept. */
export const READY_TRIES = 5;

/** What the renewal does in the world. */
export interface RenewalEffects {
  /** The files this page was loaded from, as the root names its own; empty where it is not the root's build. */
  own: string;
  /** Whether a reload now would lose something. */
  busy: () => boolean;
  /** The page a reload was last made for, kept across it; `null` for none. */
  tried: () => string | null;
  /** Keep `page` as the one a reload is made for. */
  remember: (page: string) => void;
  /** Close the feed; settled once the root has its connection back, or does not answer. */
  leave: () => Promise<void>;
  /** Whether the root hands its page out now: it serves two connections, and tells any other that it is busy. */
  ready: () => Promise<boolean>;
  /** Wait before the root is asked again. */
  wait: () => Promise<void>;
  /** Load the page again. */
  reload: () => void;
  /** Open the feed again, the page staying as it is. */
  back: () => void;
}

/** The files a page's entry loads, `paths` in any order, as the root names them; those of a development server left out. */
export function pageId(paths: readonly (string | null)[]): string {
  return paths
    .filter((path) => path?.startsWith('/assets/'))
    .sort()
    .join(' ');
}

/** Whether the page is another than the root's, and was not renewed: a Svelte store of that. */
export class Renewal {
  readonly #effects: RenewalEffects;
  #outdated = false;
  readonly #listeners = new Set<(outdated: boolean) => void>();

  constructor(effects: RenewalEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (outdated: boolean) => void): () => void {
    this.#listeners.add(run);
    run(this.#outdated);
    return () => this.#listeners.delete(run);
  }

  /** The feed opened, and the root serves the page `served`, `null` where it does not say. */
  opened(served: string | null): void {
    const { own, busy, tried } = this.#effects;
    const other = served !== null && own !== '' && served !== own;
    if (other && !busy() && tried() !== served) {
      void this.#renew(served);
      return;
    }
    this.#outdated = other;
    for (const run of this.#listeners) run(other);
  }

  /** Load the page `served`, once the root is sure to hand it out: a reload it turns away would lose this page. */
  async #renew(served: string): Promise<void> {
    const { remember, leave, ready, wait, reload, back } = this.#effects;
    remember(served);
    await leave();
    for (let tries = 1; ; tries += 1) {
      if (await ready()) {
        reload();
        return;
      }
      if (tries === READY_TRIES) break;
      await wait();
    }
    // The feed's next `hello` says that this page is not the root's.
    back();
  }
}
