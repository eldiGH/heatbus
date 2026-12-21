// What a coordinator's actuator channels do, in words (docs/notes/admin-page.md, "The structure"): each one's
// zone, whether its loop is open and why, and whether its actuators are fed. The why is the zone's own state, as
// the feed tells it: the channel only follows.

import { degrees } from './format.ts';
import type { Channel, Zone } from './messages.ts';

/** A channel's state at a glance: its loop open, held open or closed, or the channel in no zone. */
export type Flow = 'open' | 'kept' | 'closed' | 'unused';

/** What a channel does, in words. */
export interface ChannelWords {
  flow: Flow;
  /** Its valve: "Open", "Held open", "Closed", "Not in use". */
  valve: string;
  /** Why, from its zone's state; `null` where there is nothing to say. */
  why: string | null;
  /** Its actuators: their type, and whether they are fed. */
  feed: string;
}

/** Why a zone's loop is open or closed, from its regulation. */
function reason(zone: Zone | undefined, open: boolean): string | null {
  // A zone the feed tells nothing of has no unit and no name.
  if (!zone || zone.regulation === null) return open ? 'Nothing regulates its room: open, as a failsafe' : null;
  switch (zone.regulation) {
    case 'lost':
      return 'No reading for 30 min: a safe share of the time open';
    case 'holding':
      return 'No reading for 5 min: regulating on the last one';
    case 'boot':
      // One closed all the same is driven from another board, which has not heard of the zone's start yet.
      return open ? 'Starting: open until the first readings' : null;
    case 'ok':
      break;
  }
  if (zone.target === null) return null;
  // The guard's floor lies above what the room is set to.
  const guard = zone.setpoint !== null && zone.target > zone.setpoint ? ', the condensation guard’s floor' : '';
  if (open) return `Its room heats to ${degrees(zone.target)}${guard}`;
  return `Its room is warm enough: ${degrees(zone.current)}, to ${degrees(zone.target)}${guard}`;
}

/** What `channel` does, with its zone as the feed tells it (`undefined` where it tells none). */
export function channelWords(channel: Channel, zone: Zone | undefined): ChannelWords {
  const type = channel.nc ? 'Normally closed' : 'Normally open';
  if (channel.zone === null) return { flow: 'unused', valve: 'Not in use', why: null, feed: 'Never fed' };
  const fed = { on: 'fed', off: 'not fed', waiting: 'waiting its turn to be fed' }[channel.feed];
  const feed = `${type}, ${fed}`;
  switch (channel.valve) {
    case 'kept_open':
      return { flow: 'kept', valve: 'Held open', why: 'The minimum open pipe length holds it open', feed };
    case 'open':
      return { flow: 'open', valve: 'Open', why: reason(zone, true), feed };
    case 'closed':
      return { flow: 'closed', valve: 'Closed', why: reason(zone, false), feed };
  }
}

/** How many of a board's channels in use are open, in words; `null` with none in use. */
export function openWords(channels: readonly Channel[]): string | null {
  const used = channels.filter((channel) => channel.zone !== null);
  if (used.length === 0) return null;
  const open = used.filter((channel) => channel.valve !== 'closed').length;
  return `${open} of ${used.length} open`;
}
