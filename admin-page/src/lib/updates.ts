// Where a release's rollout stands, from what the feed tells (`heatbus_node::admin::watch`): each coordinator's
// `rollout`, what it does on each of its ports, and the root's own `update`, the image it takes itself (§12.7).
// A release reaches the root first, which tries it; meanwhile every coordinator passes it down, the devices hold
// it, and all boot it on the root's go. A device that fails it halts the rollout until it is tried again.
//
// A child coordinator's rollout is as the root last read it, up to ten seconds old a level.

import { RESTART_MS, type Status } from './link.ts';
import type { Trouble } from './attention.ts';
import { deviceName, pathWords } from './format.ts';
import type { Device, PortRollout, Update } from './messages.ts';
import { type House, hops, ordered, parent, zoneOf } from './tree.ts';
import { paceWords } from './rate.ts';
import type { State as UploadState } from './upload.ts';

/** Where one device's update stands. */
export type Standing =
  /** It runs the release. */
  | { kind: 'current' }
  /** Its version is not known: not read yet, or it does not answer. */
  | { kind: 'unknown' }
  /** It runs another version, and nothing is under way for it. */
  | { kind: 'behind' }
  /**
   * The image of `version` is being sent to it, `progress` % there. That is its coordinator's own release, which is
   * not the house's where the coordinator went back to its old one.
   */
  | { kind: 'receiving'; progress: number; version: string | null }
  /** It holds the whole image and runs its old one, until the root's go. */
  | { kind: 'holding'; version: string | null }
  /** It boots the image on trial, or runs it and has not confirmed it yet. */
  | { kind: 'trying'; version: string | null }
  /** Its coordinator waits to see what it runs now. */
  | { kind: 'settling' }
  /** The rollout is held from the page or a tool. */
  | { kind: 'paused' }
  /** The rollout is halted, since another device failed the image. */
  | { kind: 'halted' }
  /** The transfer to it broke off; it is sent the image again later by itself. */
  | { kind: 'cut_off' }
  /** It still tries an image it got before, and is sent the release after that. */
  | { kind: 'on_trial' }
  /** It failed the image of `version`: why, by its name (`UpdateError`), `null` where nothing says. */
  | { kind: 'failed'; error: string | null; version: string | null }
  /** The root did not take the image of `version`, and runs what it ran. */
  | { kind: 'refused'; error: string; version: string | null }
  /** The root tried the image of `version`, and is back on what it ran before. */
  | { kind: 'back'; error: string; version: string | null };

/** Whether a release failed on the device, by its own standing. */
export function isFailure(s: Standing): boolean {
  return s.kind === 'failed' || s.kind === 'refused' || s.kind === 'back';
}

/**
 * The release the house is to run: the one the root takes or carries, else the root's own firmware. One that the root
 * did not take, or went back from, is not: no other device starts it either.
 */
export function release(house: House): string | null {
  const { state, version } = house.update ?? { state: 'idle', version: null };
  const taking = state === 'idle' || state === 'failed' ? null : version;
  return taking ?? house.rollouts.get('root')?.version ?? house.devices.get('root')?.firmware ?? null;
}

/** The root's own standing, from its `update`. */
function ownStanding(update: Update | null, firmware: string | null, to: string | null): Standing {
  switch (update?.state) {
    case 'receiving':
      return {
        kind: 'receiving',
        progress: update.size > 0 ? Math.floor((update.received * 100) / update.size) : 0,
        version: update.version,
      };
    case 'ready':
      return { kind: 'settling' };
    case 'trial':
      return { kind: 'trying', version: firmware };
    case 'failed':
      return { kind: 'refused', error: update.error, version: update.version };
    case 'idle':
      // An old image says after its start why the new one's trial failed.
      if (update.error.startsWith('trial_')) return { kind: 'back', error: update.error, version: update.version };
      break;
    case undefined:
      break;
  }
  if (firmware === null) return { kind: 'unknown' };
  return firmware === to ? { kind: 'current' } : { kind: 'behind' };
}

/** What `device`'s port of its coordinator's rollout says of it, and the version of the image it is offered. */
function portOf(house: House, device: Device): { port: PortRollout | null; version: string | null } {
  const above = parent(device.path);
  const rollout = above === null ? undefined : house.rollouts.get(above);
  const number = hops(device.path)?.at(-1);
  const port = number === undefined ? null : (rollout?.ports[number - 1] ?? null);
  return { port, version: rollout?.version ?? null };
}

/**
 * Whether the release is halted: a failure of it anywhere halts the root's rollout, and that every other. A halt of the
 * release before does not count, which the root's rollout still tells while the root takes the next one.
 */
function halted(house: House): boolean {
  const root = house.rollouts.get('root');
  return root?.version === release(house) && root.ports.some((port) => port?.state === 'halted');
}

/** Where `device`'s update stands. */
export function standing(house: House, device: Device): Standing {
  const to = release(house);
  if (device.path === 'root') return ownStanding(house.update, device.firmware, to);
  const { port, version } = portOf(house, device);
  // One that was given up on may have come to run the release after all; but while it does not answer, its version is
  // only what it said last, on the trial it was lost in.
  const lost = port?.failed === true && device.stale;
  const current = device.firmware !== null && device.firmware === to && !lost;
  const failed = port?.failed === true && !current;
  const heldBack = port?.state === 'halted' || (port?.state === 'paused' && !house.rollouts.get('root')?.paused);
  // A failure and a halt end with the next release, which nobody has offered the device yet.
  if (version !== to && !halted(house) && (failed || heldBack)) return { kind: current ? 'current' : 'behind' };
  if (failed) return { kind: 'failed', error: port.error, version };
  switch (port?.state) {
    case 'sending':
      return (port.progress ?? 0) >= 100
        ? { kind: 'trying', version }
        : { kind: 'receiving', progress: port.progress ?? 0, version };
    case 'holding':
      return { kind: 'holding', version };
    case 'settling':
      if (current) return { kind: 'current' };
      if (port.error === 'cut_off' || port.error === 'on_trial') return { kind: port.error };
      return { kind: 'settling' };
    case 'paused':
      if (current) return { kind: 'current' };
      // A coordinator below holds its own for a halt above it as for a pause: a pause is the root's alone.
      return { kind: heldBack ? 'halted' : 'paused' };
    case 'halted':
      return current ? { kind: 'current' } : { kind: 'halted' };
    case 'done':
    case undefined:
      break;
  }
  if (device.firmware === null) return { kind: 'unknown' };
  return current ? { kind: 'current' } : { kind: 'behind' };
}

/** A device with where its update stands. */
export interface Row {
  device: Device;
  depth: number;
  standing: Standing;
}

/** What the house does about its release, the furthest from done first. */
export type Phase =
  /** The root did not take the image, or tried it and went back to its old one. */
  | 'refused'
  /** A device failed the image: nothing more is sent or booted until it is tried again. */
  | 'halted'
  /** Held from the page or a tool. */
  | 'paused'
  /** The root takes the image. */
  | 'receiving'
  /** The root holds the image and restarts into it. */
  | 'ready'
  /** The root tries the release; the devices are sent it meanwhile and wait for its go. */
  | 'trial'
  /** The devices take the release. */
  | 'rolling'
  /** A transfer broke off, and nothing else is under way: it is tried again later. */
  | 'waiting'
  /** Some device runs another version, and nothing is under way. */
  | 'behind'
  /** Every device runs the release. */
  | 'done';

/** The rollout as a whole. */
export interface Overview {
  release: string | null;
  phase: Phase;
  /** The devices, in the tree's order. */
  rows: Row[];
  /** How many of them run the release. */
  current: number;
  /** Whether the root's rollout is held. */
  paused: boolean;
  /** The names of the devices that failed an image. */
  failed: string[];
  /** The version of the image they failed: the release, or an older one a coordinator back on it sent its devices. */
  failedVersion: string | null;
  /** The names of those whose transfer broke off. */
  cutOff: string[];
}

const ACTIVE: readonly Standing['kind'][] = ['receiving', 'holding', 'trying', 'settling', 'on_trial'];

/** What a sentence calls `device`: its room's name, else what it is and where, as a house has several of either. */
function called(house: House, device: Device): string {
  const zone = zoneOf(house.zones, device.path);
  if (zone && device.kind === 'room_unit') return deviceName(device, zone);
  if (device.kind === 'coordinator' && device.name !== null) return device.name;
  return `The ${device.kind === 'coordinator' ? 'coordinator' : 'room unit'} on ${pathWords(device.path)}`;
}

/** Where the house's rollout stands. */
export function overview(house: House): Overview {
  const rows = ordered(house.devices).map(({ device, depth }) => ({
    device,
    depth,
    standing: standing(house, device),
  }));
  const kinds = rows.map((row) => row.standing.kind);
  const root = rows.find((row) => row.device.path === 'root')?.standing.kind;
  const paused = house.rollouts.get('root')?.paused ?? false;
  const others = rows.filter((row) => row.device.path !== 'root').map((row) => row.standing.kind);
  let phase: Phase = 'done';
  if (others.includes('failed') || halted(house)) phase = 'halted';
  else if (paused && kinds.some((kind) => kind !== 'current' && kind !== 'unknown')) phase = 'paused';
  else if (root === 'receiving') phase = 'receiving';
  else if (root === 'settling') phase = 'ready';
  else if (root === 'trying') phase = 'trial';
  else if (root === 'refused' || root === 'back') phase = 'refused';
  else if (others.some((kind) => ACTIVE.includes(kind))) phase = 'rolling';
  else if (others.includes('cut_off')) phase = 'waiting';
  else if (kinds.includes('behind') || kinds.includes('paused')) phase = 'behind';
  // A root that did not take an image, or went back from it, runs the release there is.
  const current = kinds.filter((kind) => kind === 'current' || kind === 'refused' || kind === 'back').length;
  const named = (kind: Standing['kind']) =>
    rows.filter((row) => row.standing.kind === kind).map(({ device }) => called(house, device));
  const failure = rows.map((row) => row.standing).find((s) => s.kind === 'failed');
  return {
    release: release(house),
    phase,
    rows,
    current,
    paused,
    failed: named('failed'),
    failedVersion: failure?.version ?? release(house),
    cutOff: named('cut_off'),
  };
}

/** Why an image failed, in words, from the root's name for it (`UpdateError`). */
const ERRORS: Readonly<Record<string, string>> = {
  flash: 'its flash did not take the image',
  hash: 'the image arrived damaged',
  trial_not_answered: 'on the new image it never answered its coordinator',
  trial_port: 'on the new image one of its ports stopped',
  trial_line_busy: 'its line was never quiet long enough to confirm the new image',
  trial_refused: 'the new image could not be confirmed',
  trial_reset: 'it restarted by itself while it tried the new image',
  trial_lost: 'it does not know why, perhaps it lost power while it tried the new image',
  silent: 'it has not answered since it restarted into it. Check its power and its cable',
  refused: 'it refused the image',
  signature: 'the image is not signed with the release key',
};

/** An `UpdateError`'s name in words. */
function errorWords(error: string): string {
  return ERRORS[error] ?? error.replaceAll('_', ' ');
}

/** The same for the root, which has no coordinator to answer. */
function rootErrorWords(error: string): string {
  return error === 'trial_not_answered'
    ? 'on the new image it did not get onto its Wi-Fi with this page in time, and nothing on its cable asked it anything'
    : errorWords(error);
}

/** What became of a device that failed the release `name`, and why, in words. */
function failureWords(error: string | null, name: string): string {
  const why = error === null || error === 'none' ? '' : `: ${errorWords(error)}`;
  // A trial that failed ends on the old firmware.
  if (error?.startsWith('trial_')) return `Went back to its old firmware from ${name}${why}`;
  return error === 'silent' ? `Lost while it started ${name}${why}` : `Did not take ${name}${why}`;
}

/** Where a device's update stands, in a line; `null` where it runs the release and there is nothing to say. */
export function standingWords(s: Standing, to: string | null): string | null {
  const name = to ?? 'the release';
  switch (s.kind) {
    case 'current':
      return null;
    case 'unknown':
      return 'Its firmware is not known yet';
    case 'behind':
      return `Not on ${name}`;
    case 'receiving':
      return `Receiving ${s.version ?? name}: ${s.progress} %`;
    case 'holding':
      return `Has ${s.version ?? name}, waiting for the go`;
    case 'trying':
      return `Trying ${s.version ?? name}`;
    case 'settling':
      return 'Restarting';
    case 'on_trial':
      return `Finishing an earlier update; ${name} comes next`;
    case 'cut_off':
      return `Stopped answering while it was sent ${name}: it is sent the rest by itself, at most ten minutes after it answers again`;
    case 'paused':
      return `Paused before ${name}`;
    case 'halted':
      return `Held back from ${name}`;
    case 'failed':
      return failureWords(s.error, s.version ?? name);
    case 'refused':
      return `Did not take ${s.version ?? 'a release'}: ${errorWords(s.error)}`;
    case 'back':
      return `Went back from ${s.version ?? 'a new release'}: ${errorWords(s.error)}`;
  }
}

/**
 * How long a device tries a release before it confirms it, ms: the page's own copy of the firmware's
 * (`heatbus_rp::update::CONFIRM_AFTER`); its restart and its coordinator's next look come on top.
 */
export const TRIAL_MS = 45_000;

/**
 * How far a device's update is, 0 to 100, where a bar says it; else `null`. A transfer by its bytes; a trial by its
 * time, from `since`, when it began on the page's clock, to `now`, full a moment before the device confirms.
 */
export function progress(s: Standing, since: number | undefined, now: number): number | null {
  if (s.kind === 'receiving') return s.progress;
  if (s.kind === 'holding') return 100;
  if (s.kind !== 'trying' || since === undefined) return null;
  return Math.min(100, Math.max(0, Math.floor(((now - since) * 100) / TRIAL_MS)));
}

/** What a device's row and page say of its update beside its words (`standingWords`). */
export interface DeviceUpdate {
  standing: Standing;
  /** How far its bar is, 0 to 100; `null` for none. */
  bar: number | null;
  /** How fast it gets its image and how long that still takes, in words; `null` where nobody knows. */
  pace: string | null;
}

/** The update of the device at `path`, which stands at `s`, at `now`. */
export function updateOf(house: House, path: string, s: Standing, now: number): DeviceUpdate {
  const transfer = s.kind === 'receiving' ? house.transfers.get(path) : undefined;
  return {
    standing: s,
    bar: progress(s, house.trials.get(path), now),
    // The root's is told in bytes, any other's in per cent.
    pace: transfer ? paceWords(transfer, path === 'root', now) : null,
  };
}

/** From how much of its image, in %, a root that is lost is taken to restart into it. */
const RESTARTS_FROM = 95;

/**
 * The house as it most likely is while the feed is lost: a root that had all but the end of its image has it, and
 * restarts into it, which it does before the feed can say so (bench, 21.12.2026: the page read "receiving: 99 %"
 * through the root's restart and its trial).
 */
export function whileLost(house: House): House {
  const { update } = house;
  if (update?.state !== 'receiving' || update.received * 100 < update.size * RESTARTS_FROM) return house;
  return { ...house, update: { ...update, state: 'ready' } };
}

/**
 * Whether the root, lost to this page since `status` says, restarts as far as the page knows: it said so, or it was
 * lost with its image whole or all but whole. One gone for longer than a restart takes is lost.
 */
export function restarts(status: Status, house: House, now: number): boolean {
  if (status.kind !== 'lost') return false;
  return status.restarting || (now - status.since < RESTART_MS && whileLost(house).update?.state === 'ready');
}

/**
 * What became of an image that failed on the root, in a sentence; `null` for none. It is told whatever the rollout
 * does: one halted or paused says nothing of the image the root was given since.
 */
export function rootFailure(o: Overview): string | null {
  const root = o.rows.find((row) => row.device.path === 'root')?.standing;
  if (root?.kind === 'back') {
    return `The root tried ${root.version ?? 'a new release'} and went back: ${rootErrorWords(root.error)}.`;
  }
  if (root?.kind !== 'refused') return null;
  return `The root did not take ${root.version ?? 'a release'}: ${errorWords(root.error)}.`;
}

/** Whether there is nothing to do or to know about the release: every device runs it, and nothing is held. */
export function atRest(o: Overview): boolean {
  return o.phase === 'done' && !o.paused && rootFailure(o) === null;
}

/** What the release's card offers. */
export interface Controls {
  /** "Try again": something failed, or its transfer broke off. */
  retry: boolean;
  /** "Resume" where the rollout is held, else "Pause" where there is something to hold; `null` for neither. */
  hold: 'pause' | 'resume' | null;
  /** "Dismiss": an image failed on the root. */
  dismiss: boolean;
  /** Another release may be chosen. */
  choose: boolean;
}

const UNDER_WAY: readonly Phase[] = ['receiving', 'ready', 'trial', 'rolling'];

/** What the release's card offers, with this page's own upload at `upload`. */
export function controls(o: Overview, upload: UploadState['kind']): Controls {
  // While this page sends the release, "Stop" is what holds it.
  const sending = upload === 'sending' || upload === 'stopping';
  const holdable = !atRest(o) && o.phase !== 'halted' && o.phase !== 'refused' && !sending;
  return {
    retry: o.phase === 'halted' || o.rows.some((row) => row.standing.kind === 'cut_off'),
    hold: o.paused ? 'resume' : holdable ? 'pause' : null,
    dismiss: rootFailure(o) !== null,
    // Not while the root takes or tries one, or the devices do.
    choose: !UNDER_WAY.includes(o.phase),
  };
}

/** How many devices are where, as the release's card counts them: `word` as in "2 receiving". */
export interface Tally {
  word: string;
  count: number;
  /** Whether it is a failure. */
  bad: boolean;
}

/** The card's words, in the order they stand in, whatever the counts: a word does not change its place. */
const TALLIED = [
  'done',
  'failed',
  'trying',
  'restarting',
  'receiving',
  'waiting',
  'paused',
  'held back',
  'behind',
  'not known yet',
] as const;

/** Under which of the card's words a device counts; its own row says it closer (`standingWords`). */
function tallied(s: Standing, phase: Phase): (typeof TALLIED)[number] {
  switch (s.kind) {
    case 'current':
    case 'refused':
    case 'back':
      // The last two are the root's, which did not take an image, or went back from it: it runs the release there is.
      return 'done';
    case 'failed':
    case 'trying':
    case 'receiving':
    case 'paused':
      return s.kind;
    case 'settling':
      return 'restarting';
    case 'holding':
    case 'on_trial':
    case 'cut_off':
      return 'waiting';
    case 'halted':
      return 'held back';
    case 'behind':
      // Its turn comes only while something is under way.
      return UNDER_WAY.includes(phase) || phase === 'waiting' ? 'waiting' : 'behind';
    case 'unknown':
      return 'not known yet';
  }
}

/** How many devices are where, without the words that count none; empty where every device runs the release. */
export function tally(o: Overview): Tally[] {
  if (o.current === o.rows.length) return [];
  const words = o.rows.map((row) => tallied(row.standing, o.phase));
  return TALLIED.map((word) => ({
    word,
    count: words.filter((w) => w === word).length,
    bad: word === 'failed',
  })).filter(({ count }) => count > 0);
}

/** Whether a halt is left of a device that was given up on and runs the release after all. */
function lateOnly(o: Overview): boolean {
  return o.current === o.rows.length;
}

/** The rollout as a whole, in a sentence; `live` is whether the feed is open. */
export function phaseWords(o: Overview, live = true): string {
  const name = o.release ?? 'the release';
  const root = o.rows.find((row) => row.device.path === 'root')?.standing;
  switch (o.phase) {
    case 'done':
      return o.release === null ? 'No device yet.' : `Every device runs ${name}.`;
    case 'receiving':
      return `The root is receiving ${name}${root?.kind === 'receiving' ? `: ${root.progress} %` : ''}.`;
    case 'ready':
      return `The root has ${name} and restarts into it. This page loses it for about a minute, and finds it again by itself.`;
    case 'trial':
      if (!live) {
        return `The root was trying ${name} when this page lost it. If ${name} does not work, the root goes back to its old version by itself within two minutes.`;
      }
      return `The root is trying ${name}. The other devices get it meanwhile, and start it once the root has run it well for a minute.`;
    case 'rolling':
      return `The devices are taking ${name}.`;
    case 'paused':
      return `The rollout of ${name} is paused: nothing new is sent, and no device starts it.`;
    case 'refused':
      return `${rootFailure(o) ?? ''} Every device stays on ${name}.`.trimStart();
    case 'halted': {
      if (lateOnly(o)) {
        return `Every device runs ${name}, but one was given up on before it answered, so the rollout still counts as halted. That ends by itself once the device has answered for a minute; "Try again" ends it at once.`;
      }
      const who = o.failed.length > 0 ? listed(o.failed) : 'A device';
      return `${who} did not take ${o.failedVersion ?? name}, so the rollout is halted: the other devices keep the version they run. Try again, or install another release.`;
    }
    case 'waiting':
      return `${listed(o.cutOff)} stopped answering while being sent ${name}, and gets the rest by itself, at most ten minutes after it answers again.`;
    case 'behind':
      return `Not every device runs ${name}, and nothing is under way.`;
  }
}

/** `names` as a sentence lists them. */
function listed(names: readonly string[]): string {
  return names.length < 2
    ? names.join('')
    : `${names.slice(0, -1).join(', ')} and ${(names.at(-1) ?? '').replace(/^The /, 'the ')}`;
}

/**
 * What the updates want looked at from any page, the image that failed on the root first: a release that failed
 * somewhere, or one held and forgotten.
 */
export function updateTroubles(house: House): Trouble[] {
  const o = overview(house);
  const troubles: Trouble[] = [];
  const failure = rootFailure(o);
  if (failure !== null) troubles.push({ severity: 'wait', text: failure.replace(/\.$/, '') });
  const name = o.release ?? 'the release';
  if (o.phase === 'halted' && lateOnly(o)) {
    troubles.push({ severity: 'note', text: `Every device runs ${name}, but the rollout still counts as halted` });
  } else if (o.phase === 'halted') {
    const who = o.failed.length > 0 ? listed(o.failed) : 'A device';
    troubles.push({ severity: 'wait', text: `${who} did not take ${o.failedVersion ?? name}: the rollout is halted` });
  } else if (o.phase === 'paused') {
    troubles.push({ severity: 'note', text: `The rollout of ${name} is paused` });
  }
  return troubles;
}
