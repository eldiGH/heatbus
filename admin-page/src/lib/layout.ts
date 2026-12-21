// How the rooms are laid out: the house's own groups and their order, kept on the root (`heatbus_node::layout`),
// so every browser shows the same. The feed's `layout` message carries it whole, its bytes in base64, and the page
// sends it back the same way: the names of `GROUPS` groups, `NAME_BYTES` each padded with 0 bytes, then two bytes a
// zone, its group (1 the first, 0 none) and its place in the group. A group exists while it has a name.
//
// A `LayoutEditor` is the layout being edited in the settings: a draft beside what the feed tells, sent whole when
// saved, as a room's week is (`lib/week.ts`). Plain TypeScript with its effects passed in, and a Svelte store:
// `$editor` is its `LayoutState`.

import { type Outcome, outcomeWords } from './control.ts';

/** The most groups the root holds. */
export const GROUPS = 8;
/** The bytes of a group's name, in UTF-8. */
export const NAME_BYTES = 24;
/** The zones a house can have. */
const ZONES = 48;
/** The bytes of a layout. */
const BYTES = GROUPS * NAME_BYTES + 2 * ZONES;

/** A group of rooms. */
export interface RoomGroup {
  name: string;
  /** Its zones' numbers, in the order they are shown. */
  zones: readonly number[];
}

/** The house's groups in the order they are shown; none where the rooms go by their coordinators. */
export type Layout = readonly RoomGroup[];

/** The layout in `text`, as the root sends it; `null` where it is not one. */
export function decodeLayout(text: string): Layout | null {
  let raw: string;
  try {
    raw = atob(text);
  } catch {
    return null;
  }
  if (raw.length !== BYTES) return null;
  const bytes = Uint8Array.from(raw, (c) => c.charCodeAt(0));
  const places = Array.from({ length: ZONES }, (_, zone) => {
    const at = GROUPS * NAME_BYTES + 2 * zone;
    return { zone, group: bytes[at] ?? 0, position: bytes[at + 1] ?? 0 };
  });
  return Array.from({ length: GROUPS }, (_, g) => {
    const name = bytes.subarray(g * NAME_BYTES, (g + 1) * NAME_BYTES);
    const end = name.indexOf(0);
    const zones = places.filter(({ group }) => group === g + 1).sort((a, b) => a.position - b.position);
    return {
      name: new TextDecoder().decode(end === -1 ? name : name.subarray(0, end)),
      zones: zones.map(({ zone }) => zone),
    };
  }).filter((group) => group.name !== '');
}

/** `layout` as the root takes it: its names trimmed. */
export function encodeLayout(layout: Layout): string {
  const bytes = new Uint8Array(BYTES);
  for (const [g, group] of layout.slice(0, GROUPS).entries()) {
    bytes.set(new TextEncoder().encode(group.name.trim()).subarray(0, NAME_BYTES), g * NAME_BYTES);
    for (const [position, zone] of group.zones.entries()) {
      if (zone < ZONES) bytes.set([g + 1, position], GROUPS * NAME_BYTES + 2 * zone);
    }
  }
  return btoa(String.fromCharCode(...bytes));
}

/** Why the root would not take the group's name; `null` where it would. */
export function nameError(name: string): string | null {
  const trimmed = name.trim();
  if (trimmed === '') return 'A group needs a name.';
  if (/\p{Cc}/u.test(trimmed)) return 'A name is plain text, on one line.';
  if (new TextEncoder().encode(trimmed).length > NAME_BYTES) {
    return `Too long: at most ${NAME_BYTES} letters, and one with an accent counts as two.`;
  }
  return null;
}

/** Whether every group of `layout` has a name the root takes. */
export function sound(layout: Layout): boolean {
  return layout.every((group) => nameError(group.name) === null);
}

/** `layout` with only the zones `known`: a zone no longer in use leaves its group. */
export function only(layout: Layout, known: ReadonlySet<number>): Layout {
  return layout.map((group) => ({ ...group, zones: group.zones.filter((zone) => known.has(zone)) }));
}

/** `list` with the item at `i` moved by one, `by` -1 up or 1 down; as it was where it would leave the list. */
function shifted<T>(list: readonly T[], i: number, by: -1 | 1): T[] {
  const [item, other] = [list[i], list[i + by]];
  const next = [...list];
  if (item === undefined || other === undefined) return next;
  next[i] = other;
  next[i + by] = item;
  return next;
}

/** `layout` with a group of no name and no rooms at its end. */
export function withGroup(layout: Layout): Layout {
  return layout.length < GROUPS ? [...layout, { name: '', zones: [] }] : layout;
}

/** `layout` without group `g`: its rooms are in none. */
export function withoutGroup(layout: Layout, g: number): Layout {
  return layout.filter((_, i) => i !== g);
}

/** `layout` with group `g` named `name`. */
export function renamed(layout: Layout, g: number, name: string): Layout {
  return layout.map((group, i) => (i === g ? { ...group, name } : group));
}

/** `layout` with group `g` one place up (-1) or down (1). */
export function groupMoved(layout: Layout, g: number, by: -1 | 1): Layout {
  return shifted(layout, g, by);
}

/** `layout` with `zone` one place up (-1) or down (1) in its group. */
export function zoneMoved(layout: Layout, zone: number, by: -1 | 1): Layout {
  return layout.map((group) => {
    const i = group.zones.indexOf(zone);
    return i === -1 ? group : { ...group, zones: shifted(group.zones, i, by) };
  });
}

/** `layout` with `zone` at the end of group `g`, or in none for `null`. */
export function zonePut(layout: Layout, zone: number, g: number | null): Layout {
  return layout.map((group, i) => {
    const zones = group.zones.filter((k) => k !== zone);
    return { ...group, zones: i === g ? [...zones, zone] : zones };
  });
}

/** How long "Saved" is said, ms. */
export const SAID_MS = 4000;

/** What the layout's editor shows. */
export interface LayoutState {
  /** The layout as the root holds it; `null` until the feed told it. */
  saved: Layout | null;
  /** The layout as edited here, where that differs from the root's; else `null`. */
  draft: Layout | null;
  /** The draft is being sent. */
  saving: boolean;
  /** Why the last save failed, until the next change. */
  error: string | null;
  /** The draft was just saved: said for `SAID_MS`. */
  justSaved: boolean;
  /** The root's layout changed while this draft was edited: saving replaces what came. */
  overtaken: boolean;
}

/** What the layout's editor does in the world. */
export interface LayoutEffects {
  /** Ask the root to take `layout`, as `encodeLayout` writes it. */
  write(layout: string): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** Whether two layouts are the same, a space at a name's end included: one is typed before the next word. */
function same(a: Layout, b: Layout): boolean {
  const plain = (layout: Layout) => JSON.stringify(layout.map(({ name, zones }) => [name, zones]));
  return plain(a) === plain(b);
}

/** `layout` as the root holds it once it took it. */
function taken(layout: Layout): Layout {
  return layout.map((group) => ({ ...group, name: group.name.trim() }));
}

/** The rooms' layout being edited. */
export class LayoutEditor {
  readonly #effects: LayoutEffects;
  #state: LayoutState = {
    saved: null,
    draft: null,
    saving: false,
    error: null,
    justSaved: false,
    overtaken: false,
  };
  /** The layout being sent; the feed tells it back as the root's, perhaps before the result comes. */
  #sent: Layout | null = null;
  /** The root's layout as it told it, zones not in use included. */
  #told: Layout | null = null;
  /** The zones in use. */
  #known: ReadonlySet<number> = new Set();
  #cancelSaid: (() => void) | null = null;
  readonly #listeners = new Set<(state: LayoutState) => void>();

  constructor(effects: LayoutEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: LayoutState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /**
   * The feed tells the root's layout and the zones in use, `known`. A zone not in use is in no group shown or sent;
   * one that comes or goes is no change of the groups.
   */
  feed(layout: Layout, known: ReadonlySet<number>): void {
    const { saved, draft, overtaken } = this.#state;
    const next = only(layout, known);
    const edited = draft && only(draft, known);
    const changed = this.#told !== null && !same(only(this.#told, known), next);
    const own = this.#sent !== null && same(only(taken(this.#sent), known), next);
    this.#told = layout;
    this.#known = known;
    if (saved !== null && same(saved, next) && (draft === null || (edited !== null && same(draft, edited)))) return;
    const kept = edited !== null && !same(edited, next) ? edited : null;
    this.#set({ saved: next, draft: kept, overtaken: kept !== null && (overtaken || (changed && !own)) });
  }

  /** The user changed the layout to `layout`. */
  edit(layout: Layout): void {
    const { saved, overtaken } = this.#state;
    if (saved === null) return;
    const back = same(layout, saved);
    this.#said(false);
    this.#set({ draft: back ? null : layout, error: null, overtaken: !back && overtaken });
  }

  /** Forget the draft: the root's layout is shown again. */
  discard(): void {
    this.#set({ draft: null, error: null, overtaken: false });
  }

  /** Send the draft to the root, where it takes every name. */
  async save(): Promise<void> {
    const sent = this.#state.draft;
    if (sent === null || this.#state.saving || !sound(sent)) return;
    this.#sent = sent;
    this.#set({ saving: true, error: null });
    const outcome = await this.#effects.write(encodeLayout(sent));
    this.#sent = null;
    if (outcome.kind !== 'done') {
      this.#set({ saving: false, error: outcomeWords(outcome) });
      return;
    }
    // What was edited while it was sent stays a draft.
    const draft = this.#state.draft;
    this.#told = taken(sent);
    this.#set({
      saved: only(this.#told, this.#known),
      draft: draft !== null && !same(draft, only(sent, this.#known)) ? draft : null,
      saving: false,
      overtaken: false,
    });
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

  #set(change: Partial<LayoutState>): void {
    this.#state = { ...this.#state, ...change };
    for (const run of this.#listeners) run(this.#state);
  }
}
