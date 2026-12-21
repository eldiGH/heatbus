// Where a release's rollout stands, from what the feed tells (`heatbus_node::admin::watch`): each coordinator's
// `rollout`, what it does on each of its ports, and the root's own `update`, the image it takes itself (§12.7).
// A release reaches the root first, which tries it; meanwhile every coordinator passes it down, the devices hold
// it, and all boot it on the root's go. A device that fails it halts the rollout until it is tried again.
//
// A child coordinator's rollout is as the root last read it, up to ten seconds old a level.

import type { Device, PortRollout, Rollout, Update } from './messages.ts';
import { type House, hops, ordered, parent } from './tree.ts';

/** Where one device's update stands. */
export type Standing =
  /** It runs the release. */
  | { kind: 'current' }
  /** Its version is not known: not read yet, or it does not answer. */
  | { kind: 'unknown' }
  /** It runs another version, and nothing is under way for it. */
  | { kind: 'behind' }
  /** The image is being sent to it, `progress` % there. */
  | { kind: 'receiving'; progress: number }
  /** It holds the whole image and runs its old one, until the root's go. */
  | { kind: 'holding' }
  /** It boots the image on trial, or runs it and has not confirmed it yet. */
  | { kind: 'trying' }
  /** Its coordinator waits to see what it runs now. */
  | { kind: 'settling' }
  /** The rollout is held from the page or a tool. */
  | { kind: 'paused' }
  /** The rollout is halted, since another device failed the image. */
  | { kind: 'halted' }
  /** It failed the image: `outcome` and `error` by their names, where its coordinator's last offer was this one. */
  | { kind: 'failed'; outcome: string | null; error: string | null }
  /**
   * The root tried an image and is back on its old one, the release it runs: `error` says why by its name. Which
   * version the image was, the root no longer tells.
   */
  | { kind: 'back'; error: string };

/** The release the house is to run: the one the root takes or carries, else the root's own firmware. */
export function release(house: House): string | null {
  const taking = house.update && house.update.state !== 'idle' ? house.update.version : null;
  return taking ?? house.rollouts.get('root')?.version ?? house.devices.get('root')?.firmware ?? null;
}

/** The root's own standing, from its `update`. */
function ownStanding(update: Update | null, firmware: string | null, to: string | null): Standing {
  switch (update?.state) {
    case 'receiving':
      return { kind: 'receiving', progress: update.size > 0 ? Math.floor((update.received * 100) / update.size) : 0 };
    case 'ready':
      return { kind: 'holding' };
    case 'trial':
      return { kind: 'trying' };
    case 'failed':
      return { kind: 'failed', outcome: 'failed', error: update.error };
    case 'idle':
      // An old image says after its start why the new one's trial failed.
      if (update.error.startsWith('trial_')) return { kind: 'back', error: update.error };
      break;
    case undefined:
      break;
  }
  if (firmware === null) return { kind: 'unknown' };
  return firmware === to ? { kind: 'current' } : { kind: 'behind' };
}

/** What `device`'s port of its coordinator's rollout says of it. */
function portOf(house: House, device: Device): { rollout: Rollout; port: PortRollout | null } | null {
  const above = parent(device.path);
  const rollout = above === null ? undefined : house.rollouts.get(above);
  const number = hops(device.path)?.at(-1);
  if (!rollout || number === undefined) return null;
  return { rollout, port: rollout.ports[number - 1] ?? null };
}

/** Where `device`'s update stands. */
export function standing(house: House, device: Device): Standing {
  const to = release(house);
  if (device.path === 'root') return ownStanding(house.update, device.firmware, to);
  const told = portOf(house, device);
  const port = told?.port ?? null;
  if (told && port?.failed) {
    const { last } = told.rollout;
    const own = last.device === device.path;
    return { kind: 'failed', outcome: own ? last.outcome : null, error: own ? last.error : null };
  }
  const current = device.firmware !== null && device.firmware === to;
  switch (port?.state) {
    case 'sending':
      return (port.progress ?? 0) >= 100 ? { kind: 'trying' } : { kind: 'receiving', progress: port.progress ?? 0 };
    case 'holding':
      return { kind: 'holding' };
    case 'settling':
      return current ? { kind: 'current' } : { kind: 'settling' };
    case 'paused':
      return current ? { kind: 'current' } : { kind: 'paused' };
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
}

const ACTIVE: readonly Standing['kind'][] = ['receiving', 'holding', 'trying', 'settling'];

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
  if (others.includes('failed') || others.includes('halted')) phase = 'halted';
  else if (root === 'failed' || root === 'back') phase = 'refused';
  else if (paused && kinds.some((kind) => kind !== 'current' && kind !== 'unknown')) phase = 'paused';
  else if (root === 'receiving') phase = 'receiving';
  else if (root === 'holding') phase = 'ready';
  else if (root === 'trying') phase = 'trial';
  else if (others.some((kind) => ACTIVE.includes(kind))) phase = 'rolling';
  else if (kinds.includes('behind') || kinds.includes('paused')) phase = 'behind';
  // A root back on its old image runs the release there is.
  const current = kinds.filter((kind) => kind === 'current' || kind === 'back').length;
  return { release: release(house), phase, rows, current, paused };
}

/** Why an image failed, in words, from the root's name for it (`UpdateError`). */
const ERRORS: Readonly<Record<string, string>> = {
  flash: 'its flash did not take the image',
  hash: 'the image arrived damaged',
  trial_not_answered: 'on the new image it never answered its coordinator',
  trial_port: 'on the new image one of its ports stopped',
  trial_line_busy: 'its line was never quiet long enough to confirm the new image',
  trial_refused: 'the new image could not be confirmed',
  trial_reset: 'it restarted while it tried the new image',
  signature: 'the image is not signed with the release key',
};

/** An `UpdateError`'s name in words. */
function errorWords(error: string): string {
  return ERRORS[error] ?? error.replaceAll('_', ' ');
}

/** Why a device failed the image, in words; `null` where nothing says. */
export function failureWords(s: Extract<Standing, { kind: 'failed' }>): string | null {
  const why = s.error === null || s.error === 'none' ? null : errorWords(s.error);
  const back = s.outcome === 'rolled_back' ? 'it went back to its old firmware' : null;
  if (why !== null && back !== null) return `${why}, and ${back}`;
  return why ?? back;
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
      return `Receiving ${name}: ${s.progress} %`;
    case 'holding':
      return `Has ${name}, waiting for the go`;
    case 'trying':
      return `Trying ${name}`;
    case 'settling':
      return 'Restarting';
    case 'paused':
      return `Paused before ${name}`;
    case 'halted':
      return `Held back from ${name}`;
    case 'failed': {
      const why = failureWords(s);
      return why === null ? `Did not take ${name}` : `Did not take ${name}: ${why}`;
    }
    case 'back':
      return `Went back to ${name} after a new image: ${errorWords(s.error)}`;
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

/** The rollout as a whole, in a sentence. */
export function phaseWords(o: Overview): string {
  const name = o.release ?? 'the release';
  const root = o.rows.find((row) => row.device.path === 'root')?.standing;
  switch (o.phase) {
    case 'done':
      return o.release === null ? 'No device yet.' : `Every device runs ${name}.`;
    case 'receiving':
      return `The root is receiving ${name}${root?.kind === 'receiving' ? `: ${root.progress} %` : ''}.`;
    case 'ready':
      return `The root has ${name} and restarts into it.`;
    case 'trial':
      return `The root is trying ${name}. The other devices get it meanwhile, and start it once the root has run it well for a minute.`;
    case 'rolling':
      return `The devices are taking ${name}.`;
    case 'paused':
      return `The rollout of ${name} is paused: nothing new is sent, and no device starts it.`;
    case 'refused': {
      if (root?.kind === 'back') {
        return `The root tried a new image and went back to ${name}: ${errorWords(root.error)}.`;
      }
      const why = root?.kind === 'failed' ? failureWords(root) : null;
      return `The root did not take ${name}${why === null ? '' : `: ${why}`}.`;
    }
    case 'halted':
      return `The rollout of ${name} is halted: a device did not take it. Nothing more is sent or started until it is tried again.`;
    case 'behind':
      return `Not every device runs ${name}, and nothing is under way.`;
  }
}
