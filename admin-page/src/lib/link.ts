// The page's link to the root: the session checked, the feed opened, kept and
// opened again (docs/notes/admin-page.md). One WebSocket carries everything,
// since the root serves two connections at once and a TLS handshake costs it.
//
// - A session is checked with `GET /session` before the feed opens, since a
//   browser hides why a WebSocket was refused.
// - The feed closing with 4001 means that the session it opened under ended. The
//   session is checked again: another cookie may hold by then, where the password
//   was changed in another tab of this browser. If none does, the login.
// - 1001 is the root's own word that it restarts, as it was asked to: the same loss, but expected, so the page says
//   that and not that the root is lost, and tries more often, for as long as a restart may take.
// - Any other end (the root restarting into new firmware, Wi-Fi gone) keeps
//   what was shown, marked stale, and tries again after a growing wait.
// - The root sends its clock each second, so a feed silent for `SILENT_MS`
//   is taken as dead: a root that restarted never closes the old socket.
//
// - What the page asks goes up the same feed (`lib/control.ts`), each ask under a number the root's `result`
//   repeats. One with no result in `ASK_MS`, or whose feed ends first, is lost: the page then does not know
//   whether the root took it, and says so.
//
// - A request that goes over HTTP while the feed is open takes its place for that long (`Link.apart`).
//
// It is plain TypeScript, with its effects passed in, so `node --test` runs it.
// It is a Svelte store: `$link` in a component is its current `View`.

import type { SessionState } from './api.ts';
import { type Command, type Outcome, encode } from './control.ts';
import { type Clock, type Hello, parse } from './messages.ts';
import { EMPTY, type House, apply } from './tree.ts';

/** The close code the root ends the feed with when the session ends. */
export const SESSION_ENDED = 4001;
/** The close code the root ends the feed with before a restart it was asked for, a new release's too. */
export const GOING_AWAY = 1001;
/** How long a restart may take before the root is lost after all, ms: some 40 s with its Wi-Fi. */
export const RESTART_MS = 120_000;
/** The longest wait between two tries while it restarts. */
export const RESTART_WAIT_MS = 3000;
/** A feed with no message for this long is taken as dead. */
export const SILENT_MS = 5000;
/** How long an ask waits for its result. */
export const ASK_MS = 5000;
/** How long something set may take to the bottom of the tree before the page stops waiting for it: a coordinator two
 * levels down is asked every 10 s. */
export const DOWN_MS = 30_000;
/** The first wait before trying again, doubled each time up to `MAX_WAIT_MS`. */
export const FIRST_WAIT_MS = 1000;
/** The longest wait between two tries. */
export const MAX_WAIT_MS = 30_000;

/** The wait before try `attempt` (0 for the first after a loss). */
export function waitMs(attempt: number): number {
  return Math.min(FIRST_WAIT_MS * 2 ** Math.min(attempt, 16), MAX_WAIT_MS);
}

/** Where the link is. */
export type Status =
  /** The session is being checked, before anything is shown. */
  | { kind: 'checking' }
  /** No session: the login is shown. */
  | { kind: 'login' }
  /** The feed is opening. */
  | { kind: 'connecting' }
  /** The feed is open and its messages coming. */
  | { kind: 'live' }
  /**
   * The root cannot be reached, since `since`; the next try at `retryAt` (both ms on the page's clock);
   * `restarting` where it said that it restarts, not long ago.
   */
  | { kind: 'lost'; since: number; retryAt: number; restarting: boolean }
  /** The root answers but cannot take a session yet (503); its `reason`; the next try at `retryAt`. */
  | { kind: 'unavailable'; reason: string; retryAt: number };

/** What the page shows: the link's status and what the feed last said. */
export interface View {
  status: Status;
  /** The feed's first message, once one came; kept while the link is lost. */
  hello: Hello | null;
  /** The root's clock as last sent, and when it came on the page's clock. */
  clock: { utc: number | null; at: number } | null;
  /** The house as the feed told it; kept while the link is lost. */
  house: House;
}

/** What an open feed's socket tells the link. */
export interface Handlers {
  /** A message came, `data` as the socket gives it. */
  message(data: unknown): void;
  /** The socket closed with `code`. */
  close(code: number): void;
}

/** An open feed's socket, as the link holds it. */
export interface Socket {
  /** Send the text message `data`. */
  send(data: string): void;
  /** Close it; it tells nothing more after. */
  close(): void;
}

/** What the link does in the world. */
export interface Effects {
  /** Ask whether the session holds. */
  session(): Promise<SessionState>;
  /** Open the feed's socket, which tells `handlers` what comes. */
  open(handlers: Handlers): Socket;
  /** Now, in ms. */
  now(): number;
  /** Run `f` in `ms`; the returned function cancels it. */
  after(ms: number, f: () => void): () => void;
}

/** The link: a Svelte store of its `View`. */
export class Link {
  #effects: Effects;
  #view: View = { status: { kind: 'checking' }, hello: null, clock: null, house: EMPTY };
  #listeners = new Set<(view: View) => void>();
  #socket: Socket | null = null;
  #attempt = 0;
  #lostSince: number | null = null;
  /** Whether the root said that it restarts, and is not back yet. */
  #restarting = false;
  #cancelRetry: (() => void) | null = null;
  #maxWait = MAX_WAIT_MS;
  #cancelSilence: (() => void) | null = null;
  /** Counts each check, login and logout: a check's answer counts only while it is still the last. */
  #generation = 0;
  /** Whether a check waits for its answer: then no other starts. */
  #checking = false;
  /** The asks waiting for their results, by id, each with how to end it. */
  #asks = new Map<number, (outcome: Outcome) => void>();
  #nextAsk = 1;
  /** Those waiting for the bottom of the tree to have what was set, each with how to end its wait. */
  #downs = new Set<(there: boolean) => void>();

  constructor(effects: Effects) {
    this.#effects = effects;
  }

  /** The current view. */
  get view(): View {
    return this.#view;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (view: View) => void): () => void {
    this.#listeners.add(run);
    run(this.#view);
    return () => this.#listeners.delete(run);
  }

  /** Begin, also after `stop`: check the session, then open the feed or show the login. */
  start(): void {
    void this.#check();
  }

  /**
   * The page is being left, or loaded again: close the feed and try nothing more, showing what was shown. The root
   * serves two connections, and one left open would be missing to the page that comes next.
   */
  stop(): void {
    this.#generation += 1;
    this.#checking = false;
    this.#drop();
  }

  /** Nobody looks at the page: as `stop`, but no longer said to be live, as what is shown grows old. `start` ends it. */
  pause(): void {
    this.stop();
    if (this.#view.status.kind === 'live') this.#set({ status: { kind: 'connecting' } });
  }

  /**
   * A new session's cookie came, from a login or a change of the password: open the feed under it. Whatever the old
   * one's end began is dropped, as the feed's 4001 may come before the answer that sets the cookie.
   */
  loggedIn(): void {
    this.#generation += 1;
    this.#checking = false;
    this.#attempt = 0;
    this.#lostSince = null;
    this.#openFeed();
  }

  /** The page logged out: close the feed and show the login. */
  loggedOut(): void {
    this.#generation += 1;
    this.#checking = false;
    this.#drop();
    this.#set({ status: { kind: 'login' }, hello: null, clock: null, house: EMPTY });
  }

  /**
   * Run `request`, one that goes over HTTP, with the feed closed: the root serves two connections, so with this page
   * and another open there is none left for it. The feed is opened again where `stays` says of its result that the
   * page goes on as it was; else the caller goes on, with `loggedIn` or `loggedOut`.
   */
  async apart<T>(request: () => Promise<T>, stays: (result: T) => boolean): Promise<T> {
    this.#generation += 1;
    const generation = this.#generation;
    this.#checking = false;
    this.#drop();
    const result = await request();
    if (generation === this.#generation && stays(result)) this.#openFeed();
    return result;
  }

  /** From the next wait on, wait at most `ms` between tries: while the root is expected back at any moment. */
  waitAtMost(ms: number): void {
    this.#maxWait = ms;
  }

  /** Try now rather than at the next retry: a button, or the page shown again. Nothing while a check waits. */
  retryNow(): void {
    const kind = this.#view.status.kind;
    if ((kind === 'lost' || kind === 'unavailable') && !this.#checking) {
      this.#cancelRetry?.();
      void this.#check();
    }
  }

  /** Ask the root for `command`, or `dry` whether it would take it; how it ended. Lost at once while the feed is not live. */
  ask(command: Command, dry = false): Promise<Outcome> {
    const socket = this.#socket;
    if (!socket || this.#view.status.kind !== 'live') return Promise.resolve({ kind: 'lost' });
    const id = this.#nextAsk;
    this.#nextAsk += 1;
    return new Promise((resolve) => {
      const cancel = this.#effects.after(ASK_MS, () => {
        this.#asks.delete(id);
        resolve({ kind: 'lost' });
      });
      this.#asks.set(id, (outcome) => {
        cancel();
        resolve(outcome);
      });
      try {
        socket.send(encode(id, command, dry));
      } catch {
        // A socket closing under it: its close comes next.
        this.#asks.get(id)?.({ kind: 'lost' });
        this.#asks.delete(id);
      }
    });
  }

  /**
   * Wait until nothing that was set is on its way down the tree any more: `true` once a clock says so, `false` where
   * none does in `DOWN_MS` or the feed ends. Called on an ask's result, it speaks of that ask too: the root knows of
   * it from before it answered, and its next clock comes after. A device that does not answer is not waited for.
   */
  reached(): Promise<boolean> {
    if (this.#view.status.kind !== 'live') return Promise.resolve(false);
    return new Promise((resolve) => {
      const end = (there: boolean) => {
        cancel();
        this.#downs.delete(end);
        resolve(there);
      };
      const cancel = this.#effects.after(DOWN_MS, () => {
        end(false);
      });
      this.#downs.add(end);
    });
  }

  #set(change: Partial<View>): void {
    this.#view = { ...this.#view, ...change };
    for (const run of this.#listeners) run(this.#view);
  }

  async #check(): Promise<void> {
    this.#cancelRetry = null;
    this.#generation += 1;
    const generation = this.#generation;
    this.#checking = true;
    const state = await this.#effects.session();
    if (generation !== this.#generation) return;
    this.#checking = false;
    switch (state.kind) {
      case 'held':
        this.#openFeed();
        break;
      case 'none':
        this.loggedOut();
        break;
      case 'unavailable':
        this.#retry({ kind: 'unavailable', reason: state.reason });
        break;
      case 'unreachable':
        this.#retry(null);
        break;
    }
  }

  /** Try again after the next wait, showing `status`, or the loss where `null`. */
  #retry(status: { kind: 'unavailable'; reason: string } | null): void {
    const now = this.#effects.now();
    const restarting = this.#restarting && now - (this.#lostSince ?? now) < RESTART_MS;
    const most = restarting ? Math.min(this.#maxWait, RESTART_WAIT_MS) : this.#maxWait;
    const wait = Math.min(waitMs(this.#attempt), most);
    this.#attempt += 1;
    const retryAt = now + wait;
    // One just started may answer before it can take a session: it restarts still.
    if (status && !restarting) {
      this.#set({ status: { ...status, retryAt } });
    } else {
      this.#lostSince ??= now;
      this.#set({ status: { kind: 'lost', since: this.#lostSince, retryAt, restarting } });
    }
    this.#cancelRetry = this.#effects.after(wait, () => void this.#check());
  }

  #openFeed(): void {
    this.#drop();
    if (this.#view.status.kind !== 'lost') this.#set({ status: { kind: 'connecting' } });
    // What a socket dropped since says comes too late, and changes nothing.
    const socket: Socket = this.#effects.open({
      message: (data) => {
        if (this.#socket === socket) this.#message(data);
      },
      close: (code) => {
        if (this.#socket === socket) this.#closed(code);
      },
    });
    this.#socket = socket;
    this.#watch();
  }

  /** (Re)start the timer that takes a silent feed as dead. */
  #watch(): void {
    this.#cancelSilence?.();
    this.#cancelSilence = this.#effects.after(SILENT_MS, () => {
      this.#closed(null);
    });
  }

  #message(data: unknown): void {
    if (typeof data !== 'string') return;
    const message = parse(data);
    if (!message) return;
    this.#watch();
    const now = this.#effects.now();
    const house = apply(this.#view.house, message, now);
    switch (message.type) {
      case 'hello':
        this.#attempt = 0;
        this.#lostSince = null;
        this.#restarting = false;
        this.#set({ status: { kind: 'live' }, hello: message, house });
        break;
      case 'clock':
        this.#clock(message, now, house);
        break;
      case 'zone':
      case 'device':
      case 'rollout':
      case 'board':
      case 'update':
      case 'layout':
      case 'house':
      case 'network':
      case 'mqtt':
      case 'certificate':
      case 'away':
      case 'weeks':
      case 'gone':
        this.#set({ house });
        break;
      case 'result': {
        const end = this.#asks.get(message.id);
        this.#asks.delete(message.id);
        if (message.error !== null) end?.({ kind: 'refused', reason: message.error });
        else {
          const { cells, levels, changed, networks, told } = message;
          end?.({
            kind: 'done',
            ...(cells === null ? {} : { cells }),
            ...(levels === null ? {} : { levels }),
            ...(changed === null ? {} : { changed }),
            ...(networks === null ? {} : { networks }),
            ...(Object.keys(told).length === 0 ? {} : { told }),
          });
        }
        break;
      }
      case 'unknown':
        break;
    }
  }

  #clock(message: Clock, at: number, house: House): void {
    this.#set({ clock: { utc: message.utc, at }, house });
    if (!message.down) for (const end of [...this.#downs]) end(true);
  }

  /** The feed ended with `code`, or went silent where `null`. */
  #closed(code: number | null): void {
    this.#drop();
    if (code === SESSION_ENDED) {
      this.#set({ status: { kind: 'connecting' } });
      void this.#check();
    } else {
      if (code === GOING_AWAY) this.#restarting = true;
      this.#retry(null);
    }
  }

  /** Forget the socket, its timers and any retry; close it if still open. */
  #drop(): void {
    this.#cancelSilence?.();
    this.#cancelSilence = null;
    this.#cancelRetry?.();
    this.#cancelRetry = null;
    const socket = this.#socket;
    this.#socket = null;
    socket?.close();
    // Their results would have come on this socket.
    const asks = [...this.#asks.values()];
    this.#asks.clear();
    for (const end of asks) end({ kind: 'lost' });
    for (const end of [...this.#downs]) end(false);
  }
}
