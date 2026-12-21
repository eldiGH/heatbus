// The Wi-Fi networks around the root (`heatbus_node::network::nearby`), searched for when a new one is to be chosen.
// The search takes the root some seconds: that it ended shows in the `network` message's `scans`, and what it found is
// then read in pages. Plain TypeScript, and a Svelte store.

import { type Outcome, outcomeWords } from './control.ts';
import type { Network } from './messages.ts';

/** A network heard. */
export interface Nearby {
  ssid: string;
  /** Its strongest access point's signal, dBm. */
  rssi: number;
  /** Whether it asks for no password. */
  open: boolean;
}

/** How long a search may take before the page gives up on it, ms: the root's own limit is 10 s. */
export const SEARCH_MS = 15_000;
/** More networks than the root keeps: an answer that never ends is not read on. */
const MOST = 64;

/** How many of four bars `rssi` dBm fills. */
export function bars(rssi: number): 1 | 2 | 3 | 4 {
  if (rssi >= -55) return 4;
  if (rssi >= -67) return 3;
  return rssi >= -78 ? 2 : 1;
}

/** The signal `rssi` dBm in words. */
export function signalWords(rssi: number): string {
  return { 4: 'Strong', 3: 'Good', 2: 'Weak', 1: 'Very weak' }[bars(rssi)];
}

/**
 * How far above (negative) or below its place in `now` each network of both lists would stand, had those in both kept
 * their order of `before`; only those that would. Networks in one list alone do not count: they grow in or close up,
 * and push the rest as they do. `height` is a row's height.
 */
export function shifts(
  before: readonly Nearby[],
  now: readonly Nearby[],
  height: (ssid: string) => number,
): Map<string, number> {
  const tops = (list: readonly Nearby[], other: readonly Nearby[]) => {
    const kept = new Set(other.map(({ ssid }) => ssid));
    const places = new Map<string, number>();
    let top = 0;
    for (const { ssid } of list) {
      if (!kept.has(ssid)) continue;
      places.set(ssid, top);
      top += height(ssid);
    }
    return places;
  };
  const old = tops(before, now);
  const moved = new Map<string, number>();
  for (const [ssid, top] of tops(now, before)) {
    const by = (old.get(ssid) ?? top) - top;
    if (by !== 0) moved.set(ssid, by);
  }
  return moved;
}

/** What a search shows. */
export interface SearchState {
  searching: boolean;
  /** What the last search found; `null` before one ended. */
  found: readonly Nearby[] | null;
  /** Why the last search told nothing. */
  error: string | null;
}

/** What a search does in the world. */
export interface SearchEffects {
  ask(command: { type: 'wifi_scan' } | { type: 'wifi_nearby'; place: number }): Promise<Outcome>;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** The search of one view. */
export class Search {
  readonly #effects: SearchEffects;
  #state: SearchState = { searching: false, found: null, error: null };
  /** The feed's `scans` as last told; `null` before that. */
  #scans: number | null = null;
  /** Counts the searches and readings: only the last one's answers count. */
  #generation = 0;
  #cancel: (() => void) | null = null;
  readonly #listeners = new Set<(state: SearchState) => void>();

  constructor(effects: SearchEffects) {
    this.#effects = effects;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: SearchState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** The network as the feed tells it: a search that ended is read. */
  feed({ scans }: Network): void {
    const moved = this.#scans !== null && this.#scans !== scans;
    this.#scans = scans;
    if (moved && this.#state.searching) void this.#read();
  }

  /** Have the root search; what was found before stays shown meanwhile. */
  async start(): Promise<void> {
    if (this.#state.searching) return;
    this.#generation += 1;
    const generation = this.#generation;
    this.#cancel = this.#effects.after(SEARCH_MS, () => {
      this.#end({ error: 'The search did not end.' });
    });
    this.#set({ ...this.#state, searching: true, error: null });
    const outcome = await this.#effects.ask({ type: 'wifi_scan' });
    if (generation === this.#generation && outcome.kind !== 'done') this.#end({ error: outcomeWords(outcome) });
  }

  /** The view is going, or the search is no longer wanted. */
  drop(): void {
    this.#end({});
  }

  async #read(): Promise<void> {
    this.#generation += 1;
    const generation = this.#generation;
    // By name: where another page's search ends between two pages, the second may tell of a network again.
    const found = new Map<string, Nearby>();
    let place = 0;
    while (place < MOST) {
      const outcome = await this.#effects.ask({ type: 'wifi_nearby', place });
      if (generation !== this.#generation) return;
      if (outcome.kind !== 'done') {
        this.#end({ error: outcomeWords(outcome) });
        return;
      }
      if (!outcome.networks?.length) break;
      place += outcome.networks.length;
      for (const network of outcome.networks) if (!found.has(network.ssid)) found.set(network.ssid, network);
    }
    this.#end({ found: [...found.values()] });
  }

  #end(change: Partial<SearchState>): void {
    this.#generation += 1;
    this.#cancel?.();
    this.#cancel = null;
    this.#set({ ...this.#state, searching: false, ...change });
  }

  #set(state: SearchState): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
