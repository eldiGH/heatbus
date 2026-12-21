// The root's network in the settings: its time server, and another Wi-Fi tried (`heatbus_node::network::trial`).
// The root leaves its Wi-Fi for the new one a moment after it was asked, and this page's feed ends with it. It keeps
// the new one once a page with a session reached it there; else it comes back to the old one by itself, and then
// says why. A `WifiTrial` follows that from the page that asked. Plain TypeScript, and a Svelte store.

import { type Outcome, outcomeWords } from './control.ts';
import type { Network } from './messages.ts';

/** What the root takes at most: a Wi-Fi's name and a time server's, in bytes. */
const SSID_BYTES = 32;
const NTP_BYTES = 64;

/** How long the root waits for a page on the new Wi-Fi, ms, the moment before it leaves the old one with it:
 * `trial::ANSWER_MS` and `trial::TRIAL_MS`. */
export const TRIAL_MS = 302_000;

/** The page's longest wait between tries to reach the root while it tries a Wi-Fi, ms: whoever reaches it there keeps
 * it, and a root back on the old one says why. */
export const TRIAL_WAIT_MS = 3000;

/** The bytes of `text`, in base64, as the root's flat JSON takes a text. */
function base64(text: string): string {
  return btoa(String.fromCharCode(...new TextEncoder().encode(text)));
}

/** The message that sets the time server; an empty one leaves it to the network's own. */
export function ntpCommand(server: string): { type: 'ntp'; server: string } {
  return { type: 'ntp', server: base64(server.trim()) };
}

/** The message that has the root try the Wi-Fi `ssid`; an empty password for an open network. */
export function wifiCommand(ssid: string, password: string): { type: 'try_wifi'; ssid: string; password: string } {
  return { type: 'try_wifi', ssid: base64(ssid), password: base64(password) };
}

/** Why `server` is no time server's name; `null` where it may be one, or is empty. */
export function ntpError(server: string): string | null {
  const name = server.trim();
  if (!/^[\x21-\x7e]*$/.test(name)) return 'A host name or an address, without spaces.';
  return name.length > NTP_BYTES ? `Too long: at most ${NTP_BYTES} characters.` : null;
}

/** Why `ssid` is no Wi-Fi's name the root takes; `null` where it is one. Spaces count, at its ends too. */
export function ssidError(ssid: string): string | null {
  if (ssid === '') return 'A Wi-Fi has a name.';
  if (/\p{Cc}/u.test(ssid)) return 'It holds a character that cannot be typed, such as a tab.';
  return new TextEncoder().encode(ssid).length > SSID_BYTES
    ? `Too long: at most ${SSID_BYTES} characters, fewer with accented ones.`
    : null;
}

/** Why no Wi-Fi has the password `password`; `null` where one may. */
export function wifiPasswordError(password: string): string | null {
  if (!/^[\x20-\x7e]*$/.test(password)) return 'Only letters without accents, digits and signs.';
  if (password.length < 8) return 'At least 8 characters.';
  if (password.length > 64) return 'Too long: at most 63 characters.';
  return password.length === 64 && !/^[0-9a-f]{64}$/i.test(password)
    ? 'At most 63 characters, or a key of 64 hex digits.'
    : null;
}

/** Where the root's Wi-Fi stands, `state` a `WifiState`'s name. */
export function stateWords(state: string): string {
  switch (state) {
    case 'online':
      return 'Connected';
    case 'joining':
      return 'Joining';
    case 'not_found':
      return 'Not found';
    case 'wrong_password':
      return 'Wrong password';
    case 'off':
      return 'Off';
    case 'no_chip':
      return 'No Wi-Fi on this board';
    default:
      return 'Cannot join';
  }
}

/** Where the root takes the time from, by itself or as set. */
export function ntpWords({ ntp_source: source, ntp_address: address }: Network): string {
  const at = address === null ? '' : ` (${address})`;
  switch (source) {
    case 'setting':
      return `From the server set${at}.`;
    case 'dhcp':
      return `From the server the network names${at}.`;
    case 'default':
      return `From pool.ntp.org${at}: the network names no server.`;
    default:
      return 'No server asked yet.';
  }
}

/** The Wi-Fi the root goes back to from a trial of `tried`: `old`, by name, unless only the password was new. */
export function oldWords(tried: string, old: string | null): string {
  if (old === null) return 'the old Wi-Fi';
  return old === tried ? 'the old password' : `“${old}”`;
}

/** How a trial ended, in words; `now` the network the root is on. */
export function triedWords(tried: { wifi: string; outcome: string }, now: string | null): string {
  const back = ` The coordinator is back on ${oldWords(tried.wifi, now)}.`;
  const name = `“${tried.wifi}”`;
  switch (tried.outcome) {
    case 'kept':
      return `The Wi-Fi was changed to ${name}.`;
    case 'not_found':
      return `No Wi-Fi called ${name} was found. The coordinator sees 2.4 GHz networks only.${back}`;
    case 'wrong_password':
      return `${name} did not take the password.${back}`;
    case 'no_address':
      return `${name} was joined, but gave the coordinator no address.${back}`;
    case 'not_reached':
      return `Nobody opened this page over ${name} in time.${back}`;
    default:
      return `${name} could not be joined.${back}`;
  }
}

/** What the page that asked for another Wi-Fi shows of it. */
export interface TrialState {
  /** The ask is on its way. */
  asking: boolean;
  /** The Wi-Fi being tried, the one it left, and when it is back on that at the latest, on the page's clock. */
  trying: { wifi: string; from: string | null; until: number } | null;
  /** Why the last ask did not begin a trial, or that the root lost one in a restart. */
  error: string | null;
}

/** Another Wi-Fi tried from this page. It lives above the views, as the page may show the login meanwhile. */
export class WifiTrial {
  readonly #write: (command: ReturnType<typeof wifiCommand>) => Promise<Outcome>;
  readonly #now: () => number;
  #state: TrialState = { asking: false, trying: null, error: null };
  /** What the feed that was lost had last told: old, however long it is shown. `undefined` until it is lost. */
  #old: Network | null | undefined = undefined;
  readonly #listeners = new Set<(state: TrialState) => void>();

  constructor(write: (command: ReturnType<typeof wifiCommand>) => Promise<Outcome>, now: () => number) {
    this.#write = write;
    this.#now = now;
  }

  /** Svelte's store contract: `run` now and at every change. */
  subscribe(run: (state: TrialState) => void): () => void {
    this.#listeners.add(run);
    run(this.#state);
    return () => this.#listeners.delete(run);
  }

  /** Ask the root to try `wifi`, on `from` now; whether it does, as far as known. */
  async begin(wifi: string, password: string, from: string | null): Promise<boolean> {
    if (this.#state.asking) return false;
    this.#old = undefined;
    this.#set({ asking: true, trying: null, error: null });
    const outcome = await this.#write(wifiCommand(wifi, password));
    if (outcome.kind !== 'done') {
      const error = outcome.kind === 'lost' ? 'No answer from the root: it may be trying that Wi-Fi.' : null;
      this.#set({ asking: false, trying: null, error: error ?? outcomeWords(outcome) });
      return false;
    }
    this.#set({ asking: false, trying: { wifi, from, until: this.#now() + TRIAL_MS }, error: null });
    return true;
  }

  /** The link's state and what the feed last told of the network, at every change of either. */
  feed(live: boolean, network: Network | null): void {
    const trying = this.#state.trying;
    if (!trying) return;
    if (!live) {
      if (this.#old === undefined) this.#old = network;
      return;
    }
    // Before the feed is lost, and until the next one tells it anew and the root is done trying.
    if (this.#old === undefined || network === null || network === this.#old || network.trying) return;
    const told = network.tried?.wifi === trying.wifi;
    const error = told
      ? null
      : `The coordinator restarted or was set otherwise meanwhile, and is on “${network.wifi ?? ''}”.`;
    this.#set({ asking: false, trying: null, error });
  }

  #set(state: TrialState): void {
    this.#state = state;
    for (const run of this.#listeners) run(state);
  }
}
