// A release uploaded to the root (§12.7, `heatbus_node::update::upload`): the file `heatbus-release` makes
// (`heatbus-0.128.release`) read and checked here, its head shown to the root, which says at once whether it would
// take it, then the whole file sent. How far it is, the feed tells (`updates.ts`, the root receiving), as it does
// for a release that comes over the line; so do the restart and the rollout after it.
//
// The root checks everything again, the signature first of all: what is checked here only says sooner, and before
// anything is sent, that a file is the wrong one or damaged.

/** A release file, read. */
export interface Release {
  file: Blob;
  /** Its head, as the root is asked about it. */
  head: string;
  /** Its version, `0.128`. */
  version: string;
}

/** What reading a file came to. */
export type Read = { kind: 'release'; release: Release } | { kind: 'bad'; reason: string };

/** The longest head a release file has (`heatbus_node::update::upload::MAX_HEAD`). */
const MAX_HEAD = 288;

const HEAD =
  /^heatbus release signature 1\nversion (\d{1,3}\.\d{1,3})\nsize (\d{1,10})\nsha256 ([0-9a-f]{64})\nsignature [0-9a-f]{128}\n\n/;

/** The SHA-256 of `bytes` in hex, or `null` where the browser offers none (a page not over HTTPS). */
async function sha256(bytes: ArrayBuffer): Promise<string | null> {
  // Typed as always there, but absent outside a secure context.
  const subtle = (globalThis.crypto as Partial<Crypto>).subtle;
  if (!subtle) return null;
  const hash = new Uint8Array(await subtle.digest('SHA-256', bytes));
  return Array.from(hash, (byte) => byte.toString(16).padStart(2, '0')).join('');
}

/** Read `file`: a release file, whole and undamaged, or why not. */
export async function readRelease(file: Blob): Promise<Read> {
  let start: string;
  try {
    start = await file.slice(0, MAX_HEAD).text();
  } catch {
    return { kind: 'bad', reason: 'The file cannot be read.' };
  }
  const found = HEAD.exec(start);
  const [head, version, size, hash] = found ?? [];
  if (head === undefined || version === undefined || hash === undefined) {
    return {
      kind: 'bad',
      reason: 'This is not a heatbus release file. It is named like heatbus-0.128.release.',
    };
  }
  if (file.size !== head.length + Number(size)) {
    return { kind: 'bad', reason: 'The release file is not whole. Download or copy it again.' };
  }
  let actual: string | null;
  try {
    actual = await sha256(await file.slice(head.length).arrayBuffer());
  } catch {
    return { kind: 'bad', reason: 'The file cannot be read.' };
  }
  if (actual !== null && actual !== hash) {
    return { kind: 'bad', reason: 'The release file is damaged. Download or copy it again.' };
  }
  return { kind: 'release', release: { file, head, version } };
}

/** A version as numbers, `null` where it is not one. */
function numbers(version: string): [number, number] | null {
  const found = /^(\d+)\.(\d+)$/.exec(version);
  return found ? [Number(found[1]), Number(found[2])] : null;
}

/** What installing `version` means to a root that runs `running`, in a sentence. */
export function installWords(version: string, running: string | null): string {
  const [to, from] = [numbers(version), running === null ? null : numbers(running)];
  if (!to || !from) return 'Every device gets it, one after another.';
  const newer = to[0] - from[0] || to[1] - from[1];
  if (newer > 0) return `It replaces ${running} on every device.`;
  if (newer < 0) return `It is older than ${running}, which it replaces on every device.`;
  return 'The root runs this release already: it would restart into it again.';
}

/** What the root made of a release, or of its head. */
export type Answer =
  | { kind: 'taken' }
  /** The root's own text, in `reason`. */
  | { kind: 'refused'; reason: string }
  /** The connection failed, or was broken off. */
  | { kind: 'broken' };

/**
 * What a stop came to: dropped; nothing to drop, the root having it whole
 * already, or none of it yet; or no answer.
 */
export type Stopped = 'stopped' | 'late' | 'lost';

/** The root's routes for a release (`api.ts`). */
export interface Root {
  /** Whether it would take the release whose head is `head`. */
  check(head: string): Promise<Answer>;
  /** Send the whole `file`; `signal` breaks it off. */
  send(file: Blob, signal: AbortSignal): Promise<Answer>;
  /** Have it drop the release being sent, over the feed. */
  stop(): Promise<Stopped>;
}

/** Where an upload stands. */
export type State =
  | { kind: 'idle' }
  /** The file is being read. */
  | { kind: 'reading' }
  /** Read, to be installed or not. */
  | { kind: 'chosen'; release: Release }
  /** The root is asked whether it would take it. */
  | { kind: 'checking'; release: Release }
  /** It is being sent. */
  | { kind: 'sending'; release: Release }
  /** The user stopped it, and the root is told so. */
  | { kind: 'stopping'; release: Release }
  /** It was not taken; `release` where another try may help. */
  | { kind: 'failed'; reason: string; release: Release | null };

/** A root's text as a sentence of the page's. */
function sentence(text: string): string {
  const capital = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(capital) ? capital : `${capital}.`;
}

/**
 * The one upload of the page, a Svelte store of its `State`: kept above the views, so that looking at a room
 * meanwhile breaks nothing off.
 */
export class Upload {
  #root: Root;
  #state: State = { kind: 'idle' };
  #listeners = new Set<(state: State) => void>();
  /** Counts what the user began: an answer to anything before the last counts no more. */
  #generation = 0;
  #sending: AbortController | null = null;

  constructor(root: Root) {
    this.#root = root;
  }

  /** The current state. */
  get state(): State {
    return this.#state;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: State) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** The user chose `file`. */
  async choose(file: Blob): Promise<void> {
    if (this.#sending) return;
    const generation = this.#begin({ kind: 'reading' });
    const read = await readRelease(file);
    if (generation !== this.#generation) return;
    if (read.kind === 'release') this.#set({ kind: 'chosen', release: read.release });
    else this.#ended(read.reason);
  }

  /** Install the release chosen, or the one that failed, again. */
  async install(): Promise<void> {
    const state = this.#state;
    if ((state.kind !== 'chosen' && state.kind !== 'failed') || state.release === null) return;
    const { release } = state;
    const generation = this.#begin({ kind: 'checking', release });
    const checked = await this.#root.check(release.head);
    if (generation !== this.#generation) return;
    if (checked.kind !== 'taken') {
      this.#failed(checked, release, 'The coordinator does not answer. Nothing was sent.');
      return;
    }
    this.#sending = new AbortController();
    this.#set({ kind: 'sending', release });
    const sent = await this.#root.send(release.file, this.#sending.signal);
    if (generation !== this.#generation) return;
    this.#sending = null;
    // Taken: from here on the feed tells the rest.
    if (sent.kind === 'taken') this.#set({ kind: 'idle' });
    else this.#failed(sent, release, 'The upload broke off. The coordinator goes on with the release it runs.');
  }

  /** Put the file away: nothing of it was sent. */
  cancel(): void {
    if (!this.#sending) this.#begin({ kind: 'idle' });
  }

  /**
   * Stop the release being sent. The root is told, before the connection is broken off: what the browser, the
   * network or a proxy holds of the file still reaches it, and may be all of it, which it would then install.
   */
  async stop(): Promise<void> {
    const state = this.#state;
    if (state.kind !== 'sending') return;
    const generation = this.#begin({ kind: 'stopping', release: state.release });
    const stopped = await this.#root.stop();
    this.#sending?.abort();
    this.#sending = null;
    if (generation !== this.#generation) return;
    if (stopped === 'stopped') this.#set({ kind: 'idle' });
    else if (stopped === 'late')
      this.#ended('The root could not stop it: it may have the whole release already, and restart into it.');
    else this.#ended('The root did not answer: it may still install the release.');
  }

  #ended(reason: string): void {
    this.#set({ kind: 'failed', reason, release: null });
  }

  #failed(answer: Answer, release: Release, broken: string): void {
    const reason = answer.kind === 'refused' ? sentence(answer.reason) : broken;
    this.#set({ kind: 'failed', reason, release });
  }

  #begin(state: State): number {
    this.#generation += 1;
    this.#set(state);
    return this.#generation;
  }

  #set(state: State): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
