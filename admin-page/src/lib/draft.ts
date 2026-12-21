// Settings edited as a draft: a room's, or the house's (`lib/settings.ts`). A form of plain values, one a field: what
// the feed tells is shown until a field is changed here, and a save sends only the fields changed, so two browsers
// that change different ones do not undo each other. Plain TypeScript with its effects passed in, and a Svelte
// store: `$draft` is its `DraftState`.

import { type Outcome, outcomeWords } from './control.ts';

/** How long "Saved" is said, ms. */
export const SAID_MS = 4000;

/** What a draft's form shows. */
export interface DraftState<T> {
  /** Every field: as changed here, else as the root holds it; `null` until the feed told it. */
  shown: T | null;
  /** Whether a field differs from the root's. */
  changed: boolean;
  /** The changes are being sent. */
  saving: boolean;
  /** Why the last save failed, until the next change. */
  error: string | null;
  /** The changes were just saved: said for `SAID_MS`. */
  justSaved: boolean;
  /** A field changed here was changed elsewhere since: saving replaces that. */
  overtaken: boolean;
}

/** What a draft does in the world. */
export interface DraftEffects<T> {
  /** Ask the root to set the fields of `change`. */
  write(change: Partial<T>): Promise<Outcome>;
  /** The form as the root holds it once it took it: a name trimmed. */
  taken(form: T): T;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** The names of a form's fields. */
function fields<T extends object>(form: T): (keyof T)[] {
  return Object.keys(form) as (keyof T)[];
}

/** The fields of `form` that differ from `from`. */
function difference<T extends object>(form: T, from: T): Partial<T> {
  const change: Partial<T> = {};
  for (const key of fields(from)) if (form[key] !== from[key]) change[key] = form[key];
  return change;
}

/** A form of settings being edited. */
export class Draft<T extends object> {
  readonly #effects: DraftEffects<T>;
  /** The form as the root holds it. */
  #saved: T | null = null;
  /** The fields changed here. */
  #change: Partial<T> = {};
  /** The fields being sent, as the root will hold them: the feed may tell them back before the result comes. */
  #sent: Partial<T> = {};
  #state: DraftState<T> = {
    shown: null,
    changed: false,
    saving: false,
    error: null,
    justSaved: false,
    overtaken: false,
  };
  #cancelSaid: (() => void) | null = null;
  readonly #listeners = new Set<(state: DraftState<T>) => void>();

  constructor(effects: DraftEffects<T>) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: DraftState<T>) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** The feed tells the form as the root holds it. */
  feed(form: T): void {
    const before = this.#saved;
    if (before !== null && fields(difference(form, before)).length === 0) return;
    const change = difference({ ...form, ...this.#change }, form);
    const theirs = (key: keyof T) => before !== null && form[key] !== before[key] && form[key] !== this.#sent[key];
    this.#saved = form;
    this.#change = change;
    const changed = fields(change).length > 0;
    this.#set({ overtaken: changed && (this.#state.overtaken || fields(change).some(theirs)) });
  }

  /** The user changed the fields of `change`. */
  edit(change: Partial<T>): void {
    if (this.#saved === null) return;
    this.#change = difference({ ...this.#saved, ...this.#change, ...change }, this.#saved);
    this.#said(false);
    this.#set({ error: null, overtaken: this.#state.overtaken && fields(this.#change).length > 0 });
  }

  /** Forget the changes: what the root holds is shown again. */
  discard(): void {
    this.#change = {};
    this.#set({ error: null, overtaken: false });
  }

  /** Send the fields changed to the root. */
  async save(): Promise<void> {
    if (this.#saved === null || !this.#state.changed || this.#state.saving) return;
    const edited = this.#change;
    const sent = difference(this.#effects.taken({ ...this.#saved, ...edited }), this.#saved);
    if (fields(sent).length === 0) {
      // Only what the root would not keep, a space at a name's end.
      this.discard();
      return;
    }
    this.#sent = sent;
    this.#set({ saving: true, error: null });
    const outcome = await this.#effects.write(sent);
    this.#sent = {};
    if (outcome.kind !== 'done') {
      this.#set({ saving: false, error: outcomeWords(outcome) });
      return;
    }
    // What was changed while it was sent stays.
    const now = { ...this.#saved, ...this.#change };
    const saved = { ...this.#saved, ...sent };
    const later = difference(now, { ...this.#saved, ...edited });
    this.#saved = saved;
    this.#change = difference({ ...saved, ...later }, saved);
    this.#set({ saving: false, overtaken: false });
    this.#said(true);
  }

  /** Say "Saved" for a while, or stop saying it. */
  #said(saved: boolean): void {
    this.#cancelSaid?.();
    this.#cancelSaid = saved
      ? this.#effects.after(SAID_MS, () => {
          this.#cancelSaid = null;
          this.#set({ justSaved: false });
        })
      : null;
    if (this.#state.justSaved !== saved) this.#set({ justSaved: saved });
  }

  #set(state: Partial<DraftState<T>>): void {
    const shown = this.#saved && { ...this.#saved, ...this.#change };
    this.#state = { ...this.#state, ...state, shown, changed: fields(this.#change).length > 0 };
    for (const run of this.#listeners) run(this.#state);
  }
}
